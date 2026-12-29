#[test]
fn accepted_destination_proof_terminalizes_one_payload_and_frees_capacity_immediately() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let kura = Kura::blank_kura_for_testing();
    let (fixture, finality) = store_exact_sccp_finality_for_test(&kura, &fixture);
    let state = State::new_for_testing(World::default(), kura, LiveQueryStore::start_test());
    let mut state_block = state.block(finality.block_header.clone());
    let exact_sender = exact_sccp_fixture_sender(&fixture);
    let exact_key = test_sccp_outbound_message_key(&fixture.bundle.payload);
    let sibling_payload = sora_outbound_sccp_payload(145);
    let sibling_key = test_sccp_outbound_message_key(&sibling_payload);
    let replacement_payload = sora_outbound_sccp_payload(146);
    let replacement_key = test_sccp_outbound_message_key(&replacement_payload);
    assert_ne!(exact_key, sibling_key);
    assert_ne!(exact_key, replacement_key);
    assert_ne!(sibling_key, replacement_key);
    let proof = BridgeProof {
        range: BridgeProofRange {
            start_height: finality.finality_artifact.height,
            end_height: finality.finality_artifact.height,
        },
        payload: BridgeProofPayload::SccpDestination(fixture.bridge_proof.clone()),
    };

    let terminal_descriptor;
    let exact_index;
    {
        let mut setup = state_block.transaction();
        enable_sccp_recording_for_test(&mut setup, LaneId::SINGLE);
        seed_sccp_test_tx_call_hash(&mut setup, 0xA1);
        setup.zk.sccp.max_pending_outbound_messages = NonZeroU64::new(2).unwrap();
        fund_sccp_sender_for_test(&mut setup, &exact_sender);
        test_record_sccp_message(canonical_test_sccp_payload_bytes(&fixture.bundle.payload))
            .execute(&exact_sender, &mut setup)
            .unwrap();
        test_record_sccp_message(canonical_test_sccp_payload_bytes(&sibling_payload))
            .execute(&ALICE_ID, &mut setup)
            .unwrap();
        assert_eq!(
            setup.world.sccp_outbound_pending_usage.get().message_count,
            2
        );
        setup.apply();
    }

    {
        let mut corrupt = state_block.transaction();
        enable_sccp_recording_for_test(&mut corrupt, LaneId::SINGLE);
        corrupt.zk.max_proof_size_bytes = 32 * 1024 * 1024;
        *corrupt.world.sccp_outbound_pending_usage.get_mut() =
            SccpOutboundPendingUsageV1::default();
        let before = sccp_outbound_mutation_snapshot(&corrupt, &exact_sender);
        assert!(corrupt.world.proofs.is_empty());

        let error = SubmitBridgeProof::new(proof.clone())
            .execute(&ALICE_ID, &mut corrupt)
            .unwrap_err();
        assert!(format!("{error:?}").contains("usage underflow"));
        assert!(corrupt.world.proofs.is_empty());
        assert_eq!(
            sccp_outbound_mutation_snapshot(&corrupt, &exact_sender),
            before
        );
    }

    {
        let mut stx = state_block.transaction();
        enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
        seed_sccp_test_tx_call_hash(&mut stx, 0xA2);
        stx.zk.max_proof_size_bytes = 32 * 1024 * 1024;
        stx.zk.sccp.max_pending_outbound_messages = NonZeroU64::new(2).unwrap();

        let exact_pending = stx
            .world
            .sccp_outbound_pending_messages
            .get(&exact_key)
            .cloned()
            .unwrap();
        let sibling_pending = stx
            .world
            .sccp_outbound_pending_messages
            .get(&sibling_key)
            .cloned()
            .unwrap();
        terminal_descriptor = exact_pending.descriptor();
        exact_index = SccpOutboundMessageIndexKeyV1::new(exact_key, &exact_pending).unwrap();
        let usage_before = *stx.world.sccp_outbound_pending_usage.get();
        let expected_after = usage_before
            .checked_remove_payload(exact_pending.payload_bytes.len())
            .unwrap();
        assert_eq!(expected_after.message_count, 1);

        SubmitBridgeProof::new(proof.clone())
            .execute(&ALICE_ID, &mut stx)
            .unwrap();

        assert_eq!(*stx.world.sccp_outbound_pending_usage.get(), expected_after);
        assert!(
            stx.world
                .sccp_outbound_pending_messages
                .get(&exact_key)
                .is_none()
        );
        assert_eq!(
            stx.world.sccp_outbound_pending_messages.get(&sibling_key),
            Some(&sibling_pending)
        );
        assert_eq!(
            stx.world
                .sccp_outbound_message_locator
                .get(&exact_key.message_id),
            Some(&exact_key)
        );
        assert_eq!(
            stx.world.sccp_outbound_message_index.get(&exact_index),
            Some(&())
        );
        let terminal = stx.world.sccp_outbound_proofs.get(&exact_key).unwrap();
        assert_eq!(terminal.descriptor(), terminal_descriptor);
        assert_eq!(terminal.commitment_index, exact_pending.commitment_index);

        test_record_sccp_message(canonical_test_sccp_payload_bytes(&replacement_payload))
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        assert_eq!(stx.world.sccp_outbound_pending_usage.get().message_count, 2);
        assert!(
            stx.world
                .sccp_outbound_pending_messages
                .get(&replacement_key)
                .is_some()
        );
        assert!(
            stx.world
                .sccp_outbound_pending_messages
                .get(&exact_key)
                .is_none()
        );
        stx.apply();
    }

    let mut replay = state_block.transaction();
    enable_sccp_recording_for_test(&mut replay, LaneId::SINGLE);
    replay.zk.max_proof_size_bytes = 32 * 1024 * 1024;
    let terminal_state = sccp_outbound_mutation_snapshot(&replay, &exact_sender);
    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut replay)
        .unwrap_err();
    assert!(format!("{error:?}").contains("already been accepted"));
    assert_eq!(
        sccp_outbound_mutation_snapshot(&replay, &exact_sender),
        terminal_state
    );
    assert_eq!(
        replay
            .world
            .sccp_outbound_proofs
            .get(&exact_key)
            .unwrap()
            .descriptor(),
        terminal_descriptor
    );
    assert_eq!(
        replay.world.sccp_outbound_message_index.get(&exact_index),
        Some(&())
    );
}

#[derive(Clone, Copy, Debug)]
enum SccpOutboundAdmissionCase {
    AuthorityMismatch,
    NonTairaDiscriminant,
    InsufficientBalance,
    IncompatibleScale,
    SenderIsCustody,
}

fn assert_sccp_outbound_admission_case(case: SccpOutboundAdmissionCase) {
    testing_transaction!(state, header, block, stx);
    match case {
        SccpOutboundAdmissionCase::IncompatibleScale => {
            stx.sccp_registry =
                ValidatedSccpRegistryV1::try_from_wire(test_active_eth_registry()).unwrap();
            let (asset, _) = sccp_test_settlement_ids(&stx);
            Register::account(Account::new(ALICE_ID.clone()))
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            Register::asset_definition(
                AssetDefinition::new(asset, NumericSpec::integer()).with_name("xor".to_owned()),
            )
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        }
        SccpOutboundAdmissionCase::SenderIsCustody => {
            let mut registry = test_active_eth_registry();
            registry.lanes[0].routes[0].settlement.custody_account_id = ALICE_ID.clone();
            stx.sccp_registry = ValidatedSccpRegistryV1::try_from_wire(registry).unwrap();
        }
        _ => {}
    }
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    let before = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);
    let (nonce, expected) = match case {
        SccpOutboundAdmissionCase::AuthorityMismatch => {
            (69, Some("exact canonical transaction authority"))
        }
        SccpOutboundAdmissionCase::NonTairaDiscriminant => (73, Some("exact Taira I105 account")),
        SccpOutboundAdmissionCase::InsufficientBalance => (70, None),
        SccpOutboundAdmissionCase::IncompatibleScale => (71, None),
        SccpOutboundAdmissionCase::SenderIsCustody => (72, Some("custody account must differ")),
    };
    let mut payload = sora_outbound_sccp_payload(nonce);
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
    match case {
        SccpOutboundAdmissionCase::AuthorityMismatch => {
            transfer.sender = AccountId::new(checked_keypair().public_key().clone())
                .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
                .unwrap()
                .into_bytes();
        }
        SccpOutboundAdmissionCase::NonTairaDiscriminant => {
            transfer.sender = ALICE_ID
                .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_MAINNET)
                .unwrap()
                .into_bytes();
        }
        SccpOutboundAdmissionCase::InsufficientBalance => transfer.amount = u128::MAX,
        SccpOutboundAdmissionCase::IncompatibleScale
        | SccpOutboundAdmissionCase::SenderIsCustody => {}
    }
    let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    if let Some(expected) = expected {
        assert!(
            format!("{error:?}").contains(expected),
            "{case:?}: {error:?}"
        );
    }
    assert_eq!(
        sccp_outbound_mutation_snapshot(&stx, &ALICE_ID),
        before,
        "{case:?}"
    );
}

#[test]
fn record_sccp_message_outbound_admission_matrix_is_atomic() {
    for case in [
        SccpOutboundAdmissionCase::AuthorityMismatch,
        SccpOutboundAdmissionCase::NonTairaDiscriminant,
        SccpOutboundAdmissionCase::InsufficientBalance,
        SccpOutboundAdmissionCase::IncompatibleScale,
        SccpOutboundAdmissionCase::SenderIsCustody,
    ] {
        assert_sccp_outbound_admission_case(case);
    }
}

#[cfg(feature = "bls")]
#[test]
fn record_sccp_message_rejects_unsupported_controllers_before_lock_or_outbox() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    let (settlement_asset, custody) = sccp_test_settlement_ids(&stx);
    let custody_asset = AssetId::new(settlement_asset.clone(), custody);
    let bls_key = KeyPair::try_from_seed(vec![0x74; 32], Algorithm::BlsNormal)
        .unwrap()
        .public_key()
        .clone();
    let unsupported_single = AccountId::new(bls_key.clone());
    let unsupported_multisig = AccountId::new_multisig(
        MultisigPolicy::new(1, vec![MultisigMember::new(bls_key, 1).unwrap()]).unwrap(),
    );

    for (index, (label, authority)) in [
        ("single BLS", unsupported_single),
        ("BLS multisig", unsupported_multisig),
    ]
    .into_iter()
    .enumerate()
    {
        Register::account(Account::new(authority.clone()))
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        let sender_asset = AssetId::new(settlement_asset.clone(), authority.clone());
        Mint::asset_quantity(100_u64, sender_asset.clone())
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        let sender_before = sccp_asset_balance(&stx, &sender_asset);
        let custody_before = sccp_asset_balance(&stx, &custody_asset);
        let mut payload = sora_outbound_sccp_payload(74 + u64::try_from(index).unwrap());
        let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
        let sender = authority
            .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
            .unwrap();
        assert!(sender.starts_with("test"));
        assert!(sender.len() <= iroha_sccp::SCCP_MAX_CANONICAL_TEXT_BYTES_V1);
        transfer.sender = sender.into_bytes();
        let key = test_sccp_outbound_message_key(&payload);

        let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload))
            .execute(&authority, &mut stx)
            .unwrap_err();

        assert!(
            format!("{error:?}").contains("not supported by the V1 destination contracts"),
            "unexpected {label} sender rejection: {error:?}"
        );
        assert_eq!(sccp_asset_balance(&stx, &sender_asset), sender_before);
        assert_eq!(sccp_asset_balance(&stx, &custody_asset), custody_before);
        assert!(stx.world.sccp_outbound_pending_messages.get(&key).is_none());
    }
}

#[test]
fn record_sccp_message_rejects_duplicate_outbound_key() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut stx, 0x86);

    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(
        &sora_outbound_sccp_payload(44),
    ));

    instruction.clone().execute(&ALICE_ID, &mut stx).unwrap();
    let err = instruction.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert!(format!("{err:?}").contains("already been recorded"));
}

#[test]
fn record_sccp_message_duplicate_reject_does_not_commit_partial_outbox_write() {
    let state = state_for_testing(World::default());
    let payload = sora_outbound_sccp_payload(46);
    let key = test_sccp_outbound_message_key(&payload);
    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload));

    let header = test_block_header(1);
    {
        let mut block = state.block(header);
        let mut stx = block.transaction();
        enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
        seed_sccp_test_tx_call_hash(&mut stx, 0x87);
        instruction.clone().execute(&ALICE_ID, &mut stx).unwrap();
        let err = instruction.execute(&ALICE_ID, &mut stx).unwrap_err();
        assert!(format!("{err:?}").contains("already been recorded"));
        drop(stx);
        block.commit().unwrap();
    }

    assert!(
        state
            .world
            .sccp_outbound_pending_messages
            .view()
            .get(&key)
            .is_none()
    );
}

#[test]
fn record_sccp_message_rejects_replay_after_commit_on_different_lane() {
    let state = state_for_testing(World::default());
    let payload = sora_outbound_sccp_payload(45);
    let key = test_sccp_outbound_message_key(&payload);
    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload));

    commit_sccp_outbound_for_replay(&state, &instruction, 0x88);

    assert!(
        state
            .world
            .sccp_outbound_pending_messages
            .view()
            .get(&key)
            .is_some()
    );

    let err = reject_sccp_outbound_replay(&state, instruction, 0x89);
    assert!(format!("{err:?}").contains("already been recorded"));
}

#[test]
fn record_sccp_message_rejects_hex_alias_payload_after_commit_on_different_lane() {
    let state = state_for_testing(World::default());
    let payload = sora_outbound_sccp_payload(51);
    let key = test_sccp_outbound_message_key(&payload);
    let payload_bytes = canonical_test_sccp_payload_bytes(&payload);
    let binary_instruction = test_record_sccp_message(payload_bytes.clone());
    let hex_alias_instruction =
        test_record_sccp_message(format!("0x{}", hex::encode(&payload_bytes)).into_bytes());

    commit_sccp_outbound_for_replay(&state, &binary_instruction, 0x8A);
    let err = reject_sccp_outbound_replay(&state, hex_alias_instruction, 0x8B);
    assert!(format!("{err:?}").contains("could not be decoded"));
    let record = state
        .world
        .sccp_outbound_pending_messages
        .view()
        .get(&key)
        .cloned()
        .unwrap();
    assert_eq!(
        record.payload_hash,
        iroha_sccp::payload_hash(&payload_bytes)
    );
}

fn contract_artifact_with_max_cycles(max_cycles: u64) -> (Vec<u8>, ContractManifest) {
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles,
        abi_version: 1,
    };
    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "TestContract".to_owned(),
        compiler_fingerprint: "world-isi-test".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "main".to_owned(),
            kind: dm_contract::manifest::EntryPointKind::View,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: None,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: None,
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let mut code = Vec::new();
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut artifact = meta.encode();
    artifact.extend_from_slice(&interface.encode_section());
    artifact.extend_from_slice(&code);
    let verified = ivm::verify_contract_artifact(&artifact).unwrap();
    (artifact, verified.manifest)
}

fn minimal_contract_artifact() -> (Vec<u8>, ContractManifest) {
    contract_artifact_with_max_cycles(1)
}

fn governance_lifecycle_artifact() -> (Vec<u8>, ContractManifest) {
    let (artifact, _) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku GovernanceLifecycle {
  kotoage fn run() authorize("CanEnactGovernance") {}
  hajimari() {}
  trigger governance_wake -> run {
    on time pre_commit;
    repeats indefinitely;
  }
}
"#,
        )
        .unwrap();
    let verified = ivm::verify_contract_artifact(&artifact).unwrap();
    (artifact, verified.manifest)
}

fn governance_deploy_payload(
    authority: &AccountId,
    nonce: u64,
    code_hash: Hash,
    abi_hash: Hash,
) -> DeployContractProposal {
    let code_hash_bytes: [u8; 32] = code_hash.into();
    let abi_hash_bytes: [u8; 32] = abi_hash.into();
    DeployContractProposal {
        contract_address: ContractAddress::derive(
            dm_account::address::chain_discriminant(),
            authority,
            nonce,
            DataSpaceId::UNIVERSAL,
        )
        .unwrap(),
        code_hash_hex: ContractCodeHash::new(code_hash_bytes),
        abi_hash_hex: ContractAbiHash::new(abi_hash_bytes),
        abi_version: AbiVersion::new(1),
        manifest_provenance: None,
    }
}

fn bind_contract_and_assert_hajimari(
    transaction: &mut StateTransaction<'_, '_>,
    payload: &DeployContractProposal,
    code_hash: Hash,
) {
    assert!(super::bind_contract_instance(&ALICE_ID, transaction, payload, code_hash).unwrap());
    assert!(matches!(
        crate::smartcontracts::code::pending_contract_lifecycle(
            &transaction.world,
            &payload.contract_address,
        )
        .unwrap(),
        Some(crate::smartcontracts::code::PendingContractLifecycle::Hajimari {
            code_hash: pending_code_hash,
            ..
        }) if pending_code_hash == code_hash
    ));
}

#[test]
fn governance_enactment_revalidates_abi_v1_from_consensus_state() {
    let (_, manifest) = governance_lifecycle_artifact();
    let code_hash = manifest.code_hash.unwrap();
    let abi_hash = manifest.abi_hash.unwrap();
    let mut payload = governance_deploy_payload(&ALICE_ID, 300, code_hash, abi_hash);
    payload.abi_version = AbiVersion::new(2);

    let error = super::extract_hashes(&payload).unwrap_err();
    let message = format!("{error:?}");
    assert!(message.contains("abi_version 2") && message.contains("expected 1"));
}

#[test]
fn governance_register_then_bind_stages_hajimari_from_verified_bytes() {
    let (artifact, manifest) = governance_lifecycle_artifact();
    let code_hash = manifest.code_hash.unwrap();
    let abi_hash = manifest.abi_hash.unwrap();
    testing_transaction!(state, header, block, transaction);
    transaction.world.contract_code.insert(code_hash, artifact);
    transaction
        .world
        .contract_manifests
        .insert(code_hash, manifest);
    let payload = governance_deploy_payload(&ALICE_ID, 301, code_hash, abi_hash);
    Register::account(Account::new(payload.contract_address.subject_id()))
        .execute(&ALICE_ID, &mut transaction)
        .unwrap();

    bind_contract_and_assert_hajimari(&mut transaction, &payload, code_hash);
    let trigger_id: TriggerId = "governance_wake".parse().unwrap();
    let action = transaction
        .world
        .triggers
        .time_triggers()
        .get(&trigger_id)
        .unwrap();
    let invocation = match action.executable() {
        ExecutableRef::ContractCall(invocation) => invocation,
        _ => panic!("manifest trigger must retain a typed contract call"),
    };
    assert_eq!(invocation.contract_address, payload.contract_address);
    assert_eq!(invocation.expected_code_hash, code_hash);
    assert_eq!(invocation.entrypoint, "run");
    assert!(invocation.arguments.is_none());
}

#[test]
fn governance_binding_requires_verified_bytes_before_activation() {
    let (artifact, manifest) = governance_lifecycle_artifact();
    let code_hash = manifest.code_hash.unwrap();
    let abi_hash = manifest.abi_hash.unwrap();
    testing_transaction!(state, header, block, transaction);
    let payload = governance_deploy_payload(&ALICE_ID, 302, code_hash, abi_hash);
    Register::account(Account::new(payload.contract_address.subject_id()))
        .execute(&ALICE_ID, &mut transaction)
        .unwrap();
    transaction
        .world
        .contract_manifests
        .insert(code_hash, manifest);

    let error = super::bind_contract_instance(&ALICE_ID, &mut transaction, &payload, code_hash)
        .unwrap_err();
    let message = format!("{error:?}");
    assert!(message.contains("bytecode") && message.contains("not found"));
    assert!(
        transaction
            .world
            .contract_instances
            .get(&payload.contract_address)
            .is_none()
    );

    transaction.world.contract_code.insert(code_hash, artifact);
    bind_contract_and_assert_hajimari(&mut transaction, &payload, code_hash);
}

#[test]
fn governance_binding_rejects_malformed_or_mismatched_stored_bytes() {
    let (valid_artifact, valid_manifest) = governance_lifecycle_artifact();
    let valid_artifact_for_stub = valid_artifact.clone();
    let valid_hash = valid_manifest.code_hash.unwrap();
    let abi_hash = valid_manifest.abi_hash.unwrap();
    testing_transaction!(state, header, block, transaction);

    let malformed_hash = Hash::new(b"malformed-governance-contract");
    transaction
        .world
        .contract_code
        .insert(malformed_hash, b"not-an-ivm-artifact".to_vec());
    let mut malformed_manifest = valid_manifest.clone();
    malformed_manifest.code_hash = Some(malformed_hash);
    transaction
        .world
        .contract_manifests
        .insert(malformed_hash, malformed_manifest);
    let malformed = governance_deploy_payload(&ALICE_ID, 303, malformed_hash, abi_hash);
    let error =
        super::bind_contract_instance(&ALICE_ID, &mut transaction, &malformed, malformed_hash)
            .unwrap_err();
    assert!(format!("{error:?}").contains("invalid"));
    assert!(
        transaction
            .world
            .contract_instances
            .get(&malformed.contract_address)
            .is_none()
    );

    let mismatched_hash = Hash::new(b"mismatched-governance-contract");
    assert_ne!(mismatched_hash, valid_hash);
    transaction
        .world
        .contract_code
        .insert(mismatched_hash, valid_artifact);
    let mut mismatched_manifest = valid_manifest.clone();
    mismatched_manifest.code_hash = Some(mismatched_hash);
    transaction
        .world
        .contract_manifests
        .insert(mismatched_hash, mismatched_manifest);
    let mismatched = governance_deploy_payload(&ALICE_ID, 304, mismatched_hash, abi_hash);
    let error =
        super::bind_contract_instance(&ALICE_ID, &mut transaction, &mismatched, mismatched_hash)
            .unwrap_err();
    assert!(format!("{error:?}").contains("hash does not match"));
    assert!(
        transaction
            .world
            .contract_instances
            .get(&mismatched.contract_address)
            .is_none()
    );

    transaction
        .world
        .contract_code
        .insert(valid_hash, valid_artifact_for_stub);
    let stub = ContractManifest {
        seiyaku_name: None,
        code_hash: Some(valid_hash),
        abi_hash: Some(abi_hash),
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        error_codes: None,
        kotoba: None,
        provenance: None,
    };
    transaction
        .world
        .contract_manifests
        .insert(valid_hash, stub);
    let stub_payload = governance_deploy_payload(&ALICE_ID, 305, valid_hash, abi_hash);
    let error =
        super::bind_contract_instance(&ALICE_ID, &mut transaction, &stub_payload, valid_hash)
            .unwrap_err();
    assert!(format!("{error:?}").contains("manifest payload does not match"));
    assert!(
        transaction
            .world
            .contract_instances
            .get(&stub_payload.contract_address)
            .is_none()
    );
}

#[test]
fn contract_manifest_is_immutable_for_registered_code_hash() {
    testing_transaction!(state, header, block, stx);
    bootstrap_alice_account(&mut stx);

    let signer_one = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let signer_two = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let members = vec![
        MultisigMember::new(signer_one.public_key().clone(), 1).unwrap(),
        MultisigMember::new(signer_two.public_key().clone(), 1).unwrap(),
    ];
    let authority = AccountId::new_multisig(MultisigPolicy::new(1, members).unwrap());
    Register::account(Account::new(authority.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    grant_contract_lifecycle_authority(&mut stx, &authority);

    let (artifact, unsigned_manifest) = minimal_contract_artifact();
    let code_hash = unsigned_manifest.code_hash.unwrap();
    stx.world.contract_code.insert(code_hash, artifact);
    let first_manifest = unsigned_manifest.clone().try_signed(&signer_one).unwrap();
    smart_contract_code::RegisterSmartContractCode {
        manifest: first_manifest.clone(),
    }
    .execute(&authority, &mut stx)
    .unwrap();

    smart_contract_code::RegisterSmartContractCode {
        manifest: first_manifest.clone(),
    }
    .execute(&authority, &mut stx)
    .unwrap();

    let differently_signed_manifest = unsigned_manifest.try_signed(&signer_two).unwrap();
    let err = smart_contract_code::RegisterSmartContractCode {
        manifest: differently_signed_manifest,
    }
    .execute(&authority, &mut stx)
    .unwrap_err();
    assert!(
        format!("{err:?}")
            .contains("different contract manifest already stored for this code_hash")
    );
    assert_eq!(
        stx.world.contract_manifests.get(&code_hash),
        Some(&first_manifest)
    );
}

#[test]
fn ensure_manifest_signature_rejects_malformed_ed25519_signature_r() {
    let (_artifact, manifest) = minimal_contract_artifact();
    let key_pair = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let mut manifest = manifest.try_signed(&key_pair).unwrap();
    let provenance = manifest.provenance.as_mut().unwrap();
    let valid_signature = provenance.signature.clone();

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        manifest.provenance.as_mut().unwrap().signature =
            signature_with_malformed_ed25519_r(&valid_signature, &replacement_r);

        let err = ensure_manifest_signature(&manifest).unwrap_err();
        let message = format!("{err:?}");
        assert!(
            message.contains("manifest signature verification failed"),
            "{label} manifest signature R produced unexpected error: {message}"
        );
    }
}

fn new_dummy_block_non_genesis() -> crate::block::CommittedBlock {
    new_dummy_block_at_height(NonZeroU64::new(2).unwrap())
}

fn sample_verified_lane_relay_record() -> VerifiedLaneRelayRecord {
    let valid_block = ValidBlock::new_dummy(checked_keypair().private_key());
    let block_header = valid_block.as_ref().header().clone();
    let manifest_root = [0x42; 32];
    let settlement_commitment = dm_block::consensus::LaneBlockCommitment {
        block_height: block_header.height().get(),
        lane_id: LaneId::new(4),
        lane_incarnation: iroha_crypto::Hash::new(b"lane-block-commitment-incarnation"),
        dataspace_id: DataSpaceId::new(12),
        tx_count: 1,
        total_local_amount: "0.000001".parse().unwrap(),
        total_xor_due: "0.000076".parse().unwrap(),
        total_xor_after_haircut: "0.000076".parse().unwrap(),
        total_xor_variance: "0".parse().unwrap(),
        swap_metadata: None,
        receipts: Vec::new(),
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    };
    let base_envelope =
        dm_nexus::LaneRelayEnvelope::new(block_header, None, None, settlement_commitment, 0)
            .unwrap()
            .with_manifest_root(Some(manifest_root));
    let verified_at_height = base_envelope.block_height;
    let proof_digest = Hash::new(b"sample-verified-lane-relay-external-fastpq-proof-payload");
    let envelope =
        base_envelope.with_fastpq_proof_material(Some(dm_nexus::LaneFastpqProofMaterial {
            proof_digest,
            verified_at_height,
        }));
    let fastpq_binding = dm_nexus::AxtFastpqBinding {
        parameter: "fastpq-lane-balanced".to_string(),
        source_dsid: 12,
        source_dataspace: "cbuae".to_string(),
        source_receipt_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .to_string(),
        source_tx_commitment: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            .to_string(),
        claim_type: "value_conservation".to_string(),
        claim_digest: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
            .to_string(),
        witness_commitment: "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
            .to_string(),
        policy_commitment: "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
            .to_string(),
        verified_effect_type: "aed_to_pkr_settlement".to_string(),
        corridor: "paynet-aed-to-pkr-interceptor".to_string(),
        verifier_id: "fastpq".to_string(),
        verifier_version: "v1".to_string(),
        target_dsids: vec![10],
        effect_binding: None,
    };
    VerifiedLaneRelayRecord::new(
        envelope,
        Hash::new(b"proof"),
        [0xAB; 32],
        Hash::new(b"fastpq-proof"),
        42,
        manifest_root,
        fastpq_binding,
    )
}

#[test]
fn verified_lane_relay_state_key_is_single_contract_name() {
    let record = sample_verified_lane_relay_record();
    let key = super::verified_lane_relay_state_key(&record.relay_ref).unwrap();
    let key = key.to_string();
    let expected_prefix = format!(
        "{}_{}_{}_{}_",
        dm_nexus::VERIFIED_LANE_RELAY_STATE_KEY_PREFIX,
        record.relay_ref.dataspace_id.as_u64(),
        record.relay_ref.lane_id.as_u32(),
        record.relay_ref.block_height,
    );
    assert!(key.starts_with(&expected_prefix));
    assert!(!key.contains('/'));
    let suffix = key.rsplit('_').next().unwrap();
    assert_eq!(suffix.len(), 64);
    assert!(suffix.chars().all(|ch| ch.is_ascii_hexdigit()));
}

#[test]
fn verified_lane_relay_contract_map_state_key_matches_kotodama_map_shape() {
    let record = sample_verified_lane_relay_record();
    let key = super::verified_lane_relay_state_key(&record.relay_ref).unwrap();
    let map_key = super::verified_lane_relay_contract_map_state_key(&key).unwrap();
    let map_key = map_key.to_string();
    let expected_prefix = format!("{}/", super::VERIFIED_LANE_RELAY_CONTRACT_MAP_STATE);
    assert!(map_key.starts_with(&expected_prefix));
    let suffix = map_key.rsplit('/').next().unwrap();
    assert_eq!(suffix.len(), 64);
    assert!(suffix.chars().all(|ch| ch.is_ascii_hexdigit()));
}

#[test]
fn verified_lane_relay_state_encoding_is_contract_visible_json() {
    let record = sample_verified_lane_relay_record();
    let encoded = super::encode_verified_lane_relay_record_state(&record).unwrap();
    let stored_json: Json = norito::decode_from_bytes(&encoded).unwrap();
    assert!(stored_json.get().contains("\"relay_ref\""));
    assert!(stored_json.get().contains("\"fastpq_binding\""));
    let decoded = super::decode_verified_lane_relay_record_state(&encoded).unwrap();
    assert_eq!(decoded, record);

    let old_shape = norito::to_bytes(&record).unwrap();
    assert!(super::decode_verified_lane_relay_record_state(&old_shape).is_err());
}

#[test]
fn verified_lane_relay_contract_map_state_encoding_is_pointer_abi_blob() {
    let record = sample_verified_lane_relay_record();
    let direct = super::encode_verified_lane_relay_record_state(&record).unwrap();
    let encoded = super::encode_verified_lane_relay_record_contract_map_state(&record).unwrap();

    let outer = ivm::validate_tlv_bytes(&encoded).unwrap();
    assert_eq!(outer.type_id, ivm::PointerType::NoritoBytes);
    let inner = ivm::validate_tlv_bytes(outer.payload).unwrap();
    assert_eq!(inner.type_id, ivm::PointerType::Blob);
    assert_eq!(inner.payload, direct.as_slice());

    let decoded = super::decode_verified_lane_relay_record_state(&encoded).unwrap();
    assert_eq!(decoded, record);
}

#[test]
fn load_verified_lane_relay_record_rejects_payload_ref_mismatch() {
    let record = sample_verified_lane_relay_record();
    let encoded = super::encode_verified_lane_relay_record_state(&record).unwrap();
    let mut requested_ref = record.relay_ref;
    requested_ref.lane_id = LaneId::new(requested_ref.lane_id.as_u32() + 1);
    let requested_key = super::verified_lane_relay_state_key(&requested_ref).unwrap();

    let mut world = World::default();
    world
        .smart_contract_state_mut_for_testing()
        .insert(requested_key, encoded);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query_handle);
    let view = state.view();

    let err = super::load_verified_lane_relay_record(&view, &requested_ref).unwrap_err();
    let err = format!("{err:?}");
    assert!(err.contains("verified lane relay record/key mismatch"));
}

fn new_account_in_domain(account_id: &AccountId) -> NewAccount {
    NewAccount::new(account_id.clone())
}

fn register_test_domain(
    stx: &mut StateTransaction<'_, '_>,
    domain_id: &DomainId,
    authority: &AccountId,
) {
    Register::domain(Domain::new(domain_id.clone()))
        .execute(authority, stx)
        .unwrap();
}

fn register_test_account(
    stx: &mut StateTransaction<'_, '_>,
    account_id: &AccountId,
    authority: &AccountId,
) {
    Register::account(new_account_in_domain(account_id))
        .execute(authority, stx)
        .unwrap();
}

fn register_numeric_test_asset_definition(
    stx: &mut StateTransaction<'_, '_>,
    asset_definition_id: &AssetDefinitionId,
    authority: &AccountId,
) {
    Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name(asset_definition_id.name().to_string()),
    )
    .execute(authority, stx)
    .unwrap();
}

fn domain_name_lease_entry(owner: &AccountId, domain_id: &DomainId) -> (StatePath, Vec<u8>) {
    let selector = crate::sns::selector_for_domain(domain_id).unwrap();
    let address = dm_account::AccountAddress::from_account_id(owner).unwrap();
    let record = dm_sns::NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![dm_sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    (
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    )
}

fn seed_domain_name_lease(world: &mut World, owner: &AccountId, domain_id: &DomainId) {
    let (key, record) = domain_name_lease_entry(owner, domain_id);
    world
        .smart_contract_state_mut_for_testing()
        .insert(key, record);
}

fn seed_domain_name_lease_tx(
    world: &mut WorldTransaction<'_, '_>,
    owner: &AccountId,
    domain_id: &DomainId,
) {
    let (key, record) = domain_name_lease_entry(owner, domain_id);
    world
        .smart_contract_state_mut_for_testing()
        .insert(key, record);
}

fn seed_account_alias_lease_tx(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    let selector =
        crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog).unwrap();
    let address = AccountAddress::from_account_id(owner).unwrap();
    let record = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        1_000,
        2_000,
        3_000,
        Metadata::default(),
    );
    tx.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
}

fn seed_account_alias_manage_permissions(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &AccountAlias,
) {
    tx.world.add_account_permission(
        authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(alias.dataspace),
        }),
    );
    if let Some(domain) = alias.domain_id(&tx.nexus.dataspace_catalog).unwrap() {
        tx.world.add_account_permission(
            authority,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain),
            }),
        );
    }
}

#[test]
fn grant_role_permission_records_epoch_and_revoke_clears() {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut world = World::default();

    let keypair = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());

    let role_id: RoleId = "auditor".parse().unwrap();
    let role = Role::new(role_id.clone(), authority.clone()).build(&authority);
    world.roles.insert(role_id.clone(), role);

    let state = State::new(world, kura, query_handle);
    let header = test_block_header(5);
    let mut state_block = state.block(header);
    let mut stx = state_block.transaction();

    let perm = Permission::new("can_read_all_accounts".to_string(), Json::new(()));
    Grant::role_permission(perm.clone(), role_id.clone())
        .execute(&authority, &mut stx)
        .unwrap();
    let role_after_grant = stx.world.roles.get(&role_id).unwrap();
    assert_eq!(
        role_after_grant.permission_epoch(&perm),
        Some(stx.block_height())
    );

    Revoke::role_permission(perm.clone(), role_id.clone())
        .execute(&authority, &mut stx)
        .unwrap();
    let role_after_revoke = stx.world.roles.get(&role_id).unwrap();
    assert_eq!(role_after_revoke.permission_epoch(&perm), None);
}

#[test]
fn normalize_halo2_circuit_id_and_match_variants() {
    const HALO2_IPA: &str = "halo2/ipa";
    const IVM: &str = "halo2/pasta/ipa/ivm-execution-v1";
    const IVM_ALIAS: &str = "halo2/ipa:ivm-execution-v1";
    const VOTE: &str = "halo2/pasta/ipa/zk-vote";
    const VOTE_ALIAS: &str = "halo2/ipa:zk-vote";
    const BALLOT: &str = "vote-ballot";
    const TALLY: &str = "vote-tally";
    const MERKLE8: &str = "halo2/pasta/ipa/vote-bool-commit-merkle8";
    const STARK: &str = "stark/fri/sha256-goldilocks";
    for (input, expected) in [
        (" halo2/pasta/ipa/foo ", None),
        ("halo2/pasta/foo", Some("halo2/pasta/ipa/foo")),
        ("halo2/ipa:foo", Some("halo2/pasta/ipa/foo")),
        ("", None),
    ] {
        assert_eq!(normalize_halo2_circuit_id(input).as_deref(), expected);
    }
    for (backend, registered, envelope, expected) in [
        (HALO2_IPA, IVM, IVM_ALIAS, true),
        (HALO2_IPA, IVM, "halo2/ipa:tiny-add", false),
        ("halo2/pasta/tiny-add", VOTE, VOTE_ALIAS, false),
        ("halo2/ipa:production-ready", VOTE, VOTE_ALIAS, false),
        ("halo2/ipa::ivm-execution-v1", IVM, IVM_ALIAS, false),
        ("groth16", "plain", "plain", true),
        ("groth16", "plain", "plain ", false),
    ] {
        assert_eq!(circuit_id_matches(backend, registered, envelope), expected);
    }
    for (backend, circuit, role) in [
        (HALO2_IPA, "halo2/pasta/ipa/vote-tally", BALLOT),
        (HALO2_IPA, MERKLE8, BALLOT),
        (
            "halo2/pasta/ipa/vote-bool-commit-merkle8",
            "halo2/pasta/vote-bool-commit-merkle8",
            TALLY,
        ),
        (
            HALO2_IPA,
            "halo2/pasta/ipa/vote-bool-commit-merkle8-v1",
            BALLOT,
        ),
        (HALO2_IPA, "halo2/pasta/ipa/any-circuit", BALLOT),
        (
            HALO2_IPA,
            "halo2/pasta/ipa/vote-bool-commit-merkle8evil",
            BALLOT,
        ),
        (
            HALO2_IPA,
            "halo2/pasta/ipa/vote-bool-commit-merkle32",
            TALLY,
        ),
        (
            HALO2_IPA,
            "halo2/pasta/ipa/vote-bool-commit-merkle8/vote-ballot",
            BALLOT,
        ),
        (STARK, "stark/fri/sha256-goldilocks:vote-ballot", BALLOT),
        (STARK, "stark/fri/sha256-goldilocks:vote-tally", BALLOT),
    ] {
        assert!(!voting_circuit_matches(backend, circuit, role));
    }
    for backend in [
        "halo2/pasta/tiny-add",
        "halo2/ipa:tiny-add",
        "halo2/pasta/vote-bool-commit",
        "halo2/ipa:vote-bool-commit",
        "halo2/ipa:production-ready",
        "halo2/ipa:release-ready",
        "halo2/ipa:third-party-audited",
        "halo2/ipa::ivm-execution-v1",
    ] {
        assert!(!voting_circuit_matches(backend, MERKLE8, BALLOT));
        assert!(!is_no_trusted_setup_halo2_backend_id(backend));
    }
    assert!(is_no_trusted_setup_halo2_backend_id(HALO2_IPA));
}

#[test]
fn world_open_verify_admission_reserves_privacy_and_rejects_unregistered_halo2_circuits() {
    fn attachment_for(circuit_id: &str) -> (ProofAttachment, ZkOpenVerifyEnvelope) {
        let envelope = ZkOpenVerifyEnvelope::new(
            BackendTag::Halo2IpaPasta,
            circuit_id,
            [0x55; 32],
            vec![0x01],
            vec![0x02],
        );
        let proof = ProofBox::new(
            "halo2/ipa".into(),
            norito::encode_canonical(&envelope).unwrap(),
        );
        (
            ProofAttachment::new_ref(
                "halo2/ipa".into(),
                proof,
                VerifyingKeyId::new("halo2/ipa", "vk"),
            ),
            envelope,
        )
    }

    fn assert_reserved(label: &str) {
        for circuit_id in [
            label.to_owned(),
            format!("halo2/ipa::{label}"),
            format!("stark/fri/sha256-goldilocks:{label}"),
            format!("generic/namespace/{label}"),
        ] {
            let error =
                ensure_open_verify_circuit_id_is_admitted_v1("halo2/ipa", &circuit_id).unwrap_err();
            assert_isi_error_contains(error, "reserved privacy protocol label");
            assert!(normalize_halo2_circuit_id(&circuit_id).is_none());
            assert!(normalize_stark_fri_circuit_id("stark/fri", &circuit_id).is_none());
            assert!(!circuit_id_matches("halo2/ipa", &circuit_id, &circuit_id));

            let (attachment, envelope) = attachment_for(&circuit_id);
            let error =
                validate_proof_attachment(&attachment, &attachment.proof, true, Some(&envelope))
                    .unwrap_err();
            assert_isi_error_contains(error, "reserved privacy protocol label");
        }

        for malformed_alias in [
            format!(" {label}"),
            format!("{label} "),
            label.to_ascii_uppercase(),
        ] {
            let error = ensure_open_verify_circuit_id_is_admitted_v1("halo2/ipa", &malformed_alias)
                .unwrap_err();
            let message = smart_contract_instruction_error_message(error);
            assert!(message.contains("bounded portable identifier"));
            assert!(normalize_halo2_circuit_id(&malformed_alias).is_none());
            assert!(normalize_stark_fri_circuit_id("stark/fri", &malformed_alias).is_none());
            assert!(!circuit_id_matches(
                "halo2/ipa",
                &malformed_alias,
                &malformed_alias
            ));

            let (attachment, envelope) = attachment_for(&malformed_alias);
            let error =
                validate_proof_attachment(&attachment, &attachment.proof, true, Some(&envelope))
                    .unwrap_err();
            let message = smart_contract_instruction_error_message(error);
            assert!(message.contains("bounded portable identifier"));
        }

        for near_miss in [format!("generic-{label}"), format!("{label}-generic")] {
            let error =
                ensure_open_verify_circuit_id_is_admitted_v1("halo2/ipa", &near_miss).unwrap_err();
            let message = smart_contract_instruction_error_message(error);
            assert!(message.contains("production circuit registry"));
            assert!(normalize_halo2_circuit_id(&near_miss).is_some());
            assert!(normalize_stark_fri_circuit_id("stark/fri", &near_miss).is_some());
            assert!(!circuit_id_matches("halo2/ipa", &near_miss, &near_miss));

            let (attachment, envelope) = attachment_for(&near_miss);
            let error =
                validate_proof_attachment(&attachment, &attachment.proof, true, Some(&envelope))
                    .unwrap_err();
            let message = smart_contract_instruction_error_message(error);
            assert!(message.contains("production circuit registry"));
        }
    }

    for protocol in PrivacyProtocolIdV1::ALL {
        assert_reserved(protocol.canonical_label());
    }
    for label in PRIVACY_RETIRED_PROTOCOL_LABELS_V1 {
        assert_reserved(label);
    }
}

#[derive(Clone, Copy)]
enum DomainLeaseCase {
    Required,
    Replay,
    EmptyState,
    Genesis,
    Matching,
    OtherOwner,
}

fn assert_domain_lease_case(case: DomainLeaseCase) {
    let (authority, _) = gen_account_in("tenants");
    let lease_owner =
        matches!(case, DomainLeaseCase::OtherOwner).then(|| gen_account_in("tenants").0);
    let label = match case {
        DomainLeaseCase::Required | DomainLeaseCase::Replay => "leased",
        DomainLeaseCase::EmptyState => "leased-empty",
        DomainLeaseCase::Genesis => "leased-genesis",
        DomainLeaseCase::Matching => "leased-ok",
        DomainLeaseCase::OtherOwner => "leased-other",
    };
    let domain_id = DomainId::try_new(label, "world").unwrap();
    let mut world = World::default();
    if matches!(case, DomainLeaseCase::Matching) {
        seed_domain_name_lease(&mut world, &authority, &domain_id);
    } else if let Some(owner) = &lease_owner {
        assert_ne!(&authority, owner);
        seed_domain_name_lease(&mut world, owner, &domain_id);
    }
    let state = state_with_default_runtime(world);
    let history_fill = match case {
        DomainLeaseCase::Required | DomainLeaseCase::Replay => Some(0x51),
        DomainLeaseCase::Matching => Some(0x52),
        DomainLeaseCase::OtherOwner => Some(0x53),
        DomainLeaseCase::EmptyState | DomainLeaseCase::Genesis => None,
    };
    if let Some(fill) = history_fill {
        let mut hashes = state.block_hashes.block();
        hashes.push_for_tests(
            iroha_crypto::HashOf::<dm_block::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                [fill; Hash::LENGTH],
            )),
        );
        hashes.commit_for_tests();
    }
    let block = if matches!(case, DomainLeaseCase::Genesis) {
        new_dummy_block()
    } else {
        new_dummy_block_non_genesis()
    };
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.replay_compatibility = matches!(case, DomainLeaseCase::Replay);
    let result = Register::domain(Domain::new(domain_id.clone())).execute(&authority, &mut stx);
    if matches!(
        case,
        DomainLeaseCase::Required | DomainLeaseCase::OtherOwner
    ) {
        let message = result.unwrap_err().to_string();
        assert!(message.contains("active SNS domain-name lease"));
        if let Some(owner) = lease_owner {
            assert!(
                message.contains("not")
                    && message.contains(&authority.to_string())
                    && message.contains(&owner.to_string())
            );
        }
        assert!(stx.world.domains.get(&domain_id).is_none());
    } else {
        result.unwrap();
        assert!(stx.world.domains.get(&domain_id).is_some());
    }
}

#[test]
fn register_domain_enforces_sns_lease_matrix() {
    for case in [
        DomainLeaseCase::Required,
        DomainLeaseCase::Replay,
        DomainLeaseCase::EmptyState,
        DomainLeaseCase::Genesis,
        DomainLeaseCase::Matching,
        DomainLeaseCase::OtherOwner,
    ] {
        assert_domain_lease_case(case);
    }
}

#[test]
fn validate_open_verify_envelope_metadata_checks_circuit_and_commitment() {
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3, 4]);
    let commitment = hash_vk(&vk_box);
    let mut vk_rec = VerifyingKeyRecord::new_with_owner(
        1,
        TEST_HALO2_CIRCUIT_FULL_ID,
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pallas",
        [0u8; 32],
        commitment,
    );
    vk_rec.status = ConfidentialStatus::Active;
    let valid = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ALIAS,
        commitment,
        b"schema:voting:v1".to_vec(),
        vec![0xAA],
    );
    let reject = |envelope: &OpenVerifyEnvelope| {
        validate_open_verify_envelope_metadata("ballot", "halo2/ipa", envelope, &vk_rec)
            .unwrap_err()
    };
    let mut envelope = valid.clone();
    envelope.circuit_id = TEST_OTHER_HALO2_CIRCUIT_ID.to_owned();
    reject(&envelope);
    envelope = valid.clone();
    envelope.vk_hash[0] ^= 1;
    reject(&envelope);
    envelope = valid.clone();
    envelope.vk_hash = [0; 32];
    assert!(
        reject(&envelope)
            .to_string()
            .contains("verifier-key hash must be non-zero")
    );
    envelope = valid.clone();
    envelope.aux = b"ignored-hint".to_vec();
    reject(&envelope);
    assert!(validate_open_verify_envelope_metadata("ballot", "halo2/ipa", &valid, &vk_rec).is_ok());
    let mut bad_record = vk_rec.clone();
    bad_record.backend = BackendTag::Stark;
    assert!(
        validate_open_verify_envelope_metadata("ballot", "halo2/ipa", &valid, &bad_record)
            .unwrap_err()
            .to_string()
            .contains("verifying key backend mismatch")
    );
    for mutate in [
        |value: &mut OpenVerifyEnvelope| value.circuit_id.clear(),
        |value: &mut OpenVerifyEnvelope| value.public_inputs.clear(),
        |value: &mut OpenVerifyEnvelope| value.proof_bytes.clear(),
        |value: &mut OpenVerifyEnvelope| {
            value.public_inputs = vec![0xA5; dm_zk::OPEN_VERIFY_DEFAULT_MAX_PUBLIC_INPUT_BYTES + 1]
        },
    ] {
        let mut envelope = valid.clone();
        mutate(&mut envelope);
        assert!(
            reject(&envelope)
                .to_string()
                .contains("invalid OpenVerifyEnvelope")
        );
    }
}

#[test]
fn validate_open_verify_envelope_metadata_checks_schema_hash() {
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![9, 8, 7, 6]);
    let commitment = hash_vk(&vk_box);
    let schema = b"schema:voting:v1".to_vec();
    let schema_hash: [u8; 32] = iroha_crypto::Hash::new(&schema).into();
    let mut vk_rec = VerifyingKeyRecord::new_with_owner(
        1,
        TEST_HALO2_CIRCUIT_FULL_ID,
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pallas",
        schema_hash,
        commitment,
    );
    vk_rec.status = ConfidentialStatus::Active;

    let ok = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ALIAS,
        commitment,
        schema.clone(),
        vec![0xAA],
    );
    assert!(validate_open_verify_envelope_metadata("ballot", "halo2/ipa", &ok, &vk_rec).is_ok());

    let bad = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ALIAS,
        commitment,
        b"schema:voting:v2".to_vec(),
        vec![0xAA],
    );
    assert!(validate_open_verify_envelope_metadata("ballot", "halo2/ipa", &bad, &vk_rec).is_err());
}

#[test]
fn enforce_vk_max_proof_bytes_rejects_too_large() {
    let mut rec = VerifyingKeyRecord::new_with_owner(
        1,
        "halo2/pasta/ipa/max-proof",
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pallas",
        [0u8; 32],
        [0u8; 32],
    );
    rec.max_proof_bytes = 8;
    assert!(enforce_vk_max_proof_bytes("ballot", &rec, 8).is_ok());
    assert!(enforce_vk_max_proof_bytes("ballot", &rec, 9).is_err());
    rec.max_proof_bytes = 0;
    assert!(enforce_vk_max_proof_bytes("ballot", &rec, 64).is_ok());
}

#[test]
fn extract_vote_public_inputs_handles_halo2_envelope() {
    use iroha_zkp_halo2::Halo2ProofEnvelope;

    let inputs = vec![[1u8; 32], [2u8; 32], [3u8; 32], [4u8; 32], [5u8; 32]];
    let halo_env = Halo2ProofEnvelope::new(18, 1, 1, 0, inputs.clone(), vec![0xaa]).unwrap();
    let proof_bytes = halo_env.to_bytes();
    let columns: Vec<Vec<[u8; 32]>> = inputs.iter().copied().map(|v| vec![v]).collect();
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        "halo2/ipa:vote-circuit",
        [0u8; 32],
        b"schema:voting:halo2:v1".to_vec(),
        proof_bytes,
    );
    let payload = norito::encode_canonical(&envelope).unwrap();

    let parsed = extract_vote_public_inputs("halo2/ipa", &payload).unwrap();
    assert_eq!(parsed.columns, columns);
    assert_eq!(parsed.envelope.backend, BackendTag::Halo2IpaPasta);
}

#[test]
fn extract_vote_public_inputs_handles_stark_envelope() {
    use dm_zk::StarkFriOpenProofV1;

    let columns: Vec<Vec<[u8; 32]>> = vec![vec![[1u8; 32]], vec![[2u8; 32]]];
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: columns.clone(),
        envelope_bytes: vec![0xAA, 0xBB],
    };
    let proof_bytes = norito::encode_canonical(&open).unwrap();
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        "vote-circuit",
        [0u8; 32],
        b"schema:voting:stark:v1".to_vec(),
        proof_bytes,
    );
    let payload = norito::encode_canonical(&envelope).unwrap();

    let parsed = extract_vote_public_inputs("stark/fri/sha256-goldilocks", &payload).unwrap();
    assert_eq!(parsed.columns, columns);
    assert_eq!(parsed.envelope.backend, BackendTag::Stark);
}

#[test]
fn extract_vote_public_inputs_rejects_alternate_layout_outer_envelope() {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![[0x11; 32]]],
        envelope_bytes: vec![0xAA],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        "vote-circuit",
        [0u8; 32],
        b"schema:voting:stark:v1".to_vec(),
        norito::encode_canonical(&open).unwrap(),
    );
    let canonical = norito::encode_canonical(&envelope).unwrap();
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&envelope).unwrap()
    };
    assert_ne!(alternate, canonical);
    norito::decode_from_bytes::<OpenVerifyEnvelope>(&alternate).unwrap();

    let error = extract_vote_public_inputs("stark/fri/sha256-goldilocks", &alternate)
        .err()
        .unwrap();
    assert!(format!("{error:?}").contains("invalid OpenVerifyEnvelope payload"));
}

#[test]
fn extract_vote_public_inputs_rejects_alternate_layout_nested_stark_proof() {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![[0x22; 32]]],
        envelope_bytes: vec![0xBB],
    };
    let canonical_nested = norito::encode_canonical(&open).unwrap();
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate_nested = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&open).unwrap()
    };
    assert_ne!(alternate_nested, canonical_nested);
    norito::decode_from_bytes::<StarkFriOpenProofV1>(&alternate_nested).unwrap();
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        "vote-circuit",
        [0u8; 32],
        b"schema:voting:stark:v1".to_vec(),
        alternate_nested,
    );
    let canonical_outer = norito::encode_canonical(&envelope).unwrap();

    let error = extract_vote_public_inputs("stark/fri/sha256-goldilocks", &canonical_outer)
        .err()
        .unwrap();
    assert!(format!("{error:?}").contains("invalid STARK open proof payload"));
}

#[test]
fn extract_vote_public_inputs_keeps_canonical_backend_errors_distinct() {
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        "vote-circuit",
        [0u8; 32],
        b"schema:voting:v1".to_vec(),
        vec![0xCC],
    );
    let canonical = norito::encode_canonical(&envelope).unwrap();

    let tag_error = extract_vote_public_inputs("stark/fri/sha256-goldilocks", &canonical)
        .err()
        .unwrap();
    assert!(format!("{tag_error:?}").contains("unexpected OpenVerifyEnvelope backend tag"));

    let registry_error = extract_vote_public_inputs("halo2/kzg", &canonical)
        .err()
        .unwrap();
    assert!(format!("{registry_error:?}").contains("unsupported proof backends are not supported"));
}

#[test]
fn decode_open_verify_envelope_accepts_stark_backend() {
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        "stark/fri/sha256-goldilocks:dummy-circuit",
        [0u8; 32],
        vec![1, 2, 3],
        vec![4, 5, 6],
    );
    let bytes = norito::to_bytes(&envelope).unwrap();
    let proof_box = ProofBox::new("stark/fri/sha256-goldilocks".into(), bytes.clone());
    let decoded = decode_open_verify_envelope(&proof_box).unwrap();
    assert_eq!(decoded.backend, BackendTag::Stark);
    assert_eq!(decoded.circuit_id, envelope.circuit_id);
    assert_eq!(decoded.public_inputs, envelope.public_inputs);
    assert_eq!(decoded.proof_bytes, envelope.proof_bytes);
}

#[test]
fn decode_open_verify_envelope_skips_non_production_backend_labels() {
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        "halo2/ipa:tiny-add",
        [0u8; 32],
        vec![1, 2, 3],
        vec![4, 5, 6],
    );
    let bytes = norito::to_bytes(&envelope).unwrap();
    for backend in [
        " halo2/ipa",
        "halo2/ipa ",
        "halo2/ipa\n",
        "halo2/ipa\0",
        "../halo2/ipa",
        "halo2/ipa/../tiny-add",
        "halo2/ipa/orchard",
        "halo2/unknown-native-v1",
        "halo2/ipa: KZG",
        "halo2/ipa:Mock-Proof",
        " stark/fri/sha256-goldilocks",
        "stark/fri/sha256-goldilocks ",
        "stark/fri/sha256-goldilocks\0",
        "../stark/fri",
        "stark/fri/miden",
    ] {
        let proof_box = ProofBox::new(backend.into(), bytes.clone());
        assert!(decode_open_verify_envelope(&proof_box).is_none());
    }
}

#[test]
fn open_verify_backend_tag_matches_rejects_cross_family_tags() {
    use BackendTag::{Halo2IpaPasta as H, Stark as S};
    const STARK: &str = "stark/fri/sha256-goldilocks";
    for (backend, tag, expected) in [
        ("halo2/ipa", H, true),
        ("halo2/bn254", H, false),
        ("halo2/kzg", H, false),
        (STARK, S, true),
        (STARK, H, false),
        ("halo2/unknown-native-v1", H, false),
        ("unknown/privacy/backend", H, false),
    ] {
        assert_eq!(open_verify_backend_tag_matches(backend, tag), expected);
    }
    for backend in [
        "halo2/ipa",
        STARK,
        "stark/fri/poseidon2-goldilocks",
        "stark/fri/sha256_goldilocks.v1",
    ] {
        assert!(backend_requires_open_verify_envelope(backend));
    }
    for rejected_backend in [
        "halo2/bn254",
        "halo2/kzg",
        "halo2/debug",
        "halo2/mock",
        "halo2/unknown-native-v1",
        "halo2/ipa:production-ready",
        "stark/fri/random-profile",
        "stark/fri/security-review-passed",
        "unknown/privacy/backend",
    ] {
        assert!(!backend_requires_open_verify_envelope(rejected_backend));
    }
    for protocol_name in [
        "halo2-ipa-orchard",
        "groth16-bls12-377",
        "fcmp-plus-plus-curve-tree",
        "lattice-pcs-sis",
        "miden-stark",
        "aztec-plonkish-private-kernel",
        "pq-masp-stark-fri",
        "anonymous-pgc",
        "verange",
        "zkat",
        "zk-ams",
        "vega-existing-credential-zk",
        "silent-threshold-anoncred",
        "zk-x509",
        "sis-hints-anoncred-pq-v0",
        "sis-with-hints",
    ] {
        assert!(!open_verify_backend_tag_matches(protocol_name, H));
        assert!(!open_verify_backend_tag_matches(protocol_name, S));
    }
}

#[test]
fn validate_proof_attachment_rejects_mismatched_attachment_triples() {
    const IPA: &str = "halo2/ipa";
    const STARK: &str = "stark/fri";
    const UNKNOWN: &str = "halo2/unknown-native-v1";
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ID,
        [0u8; 32],
        Vec::new(),
        vec![1, 2, 3],
    );
    let proof = ProofBox::new(IPA.into(), norito::to_bytes(&envelope).unwrap());
    let valid = ProofAttachment::new_ref(IPA.into(), proof.clone(), VerifyingKeyId::new(IPA, "vk"));
    assert!(validate_proof_attachment(&valid, &proof, true, Some(&envelope)).is_ok());
    assert_isi_error_contains(
        validate_proof_attachment(&valid, &proof, true, None).unwrap_err(),
        "OpenVerifyEnvelope",
    );
    for (outer_backend, proof_backend, vk_backend, expected) in [
        (STARK, IPA, STARK, "proof backend mismatch"),
        (IPA, IPA, STARK, "verifying key backend mismatch"),
        ("halo2/kzg", "halo2/kzg", "halo2/kzg", "trusted-setup"),
        ("halo2/mock", "halo2/mock", "halo2/mock", "developer-only"),
        (UNKNOWN, UNKNOWN, UNKNOWN, "unsupported proof backends"),
    ] {
        let candidate = ProofBox::new(proof_backend.into(), norito::to_bytes(&envelope).unwrap());
        let attachment = ProofAttachment::new_ref(
            outer_backend.into(),
            candidate.clone(),
            VerifyingKeyId::new(vk_backend, "vk"),
        );
        assert_isi_error_contains(
            validate_proof_attachment(&attachment, &candidate, true, Some(&envelope)).unwrap_err(),
            expected,
        );
    }
    for (backend, tag) in [
        ("halo2/debug", BackendTag::Halo2IpaPasta),
        ("halo2/mock", BackendTag::Halo2IpaPasta),
        ("stark/fri/mock", BackendTag::Stark),
    ] {
        assert!(!open_verify_backend_tag_matches(backend, tag));
    }
}

#[test]
fn resolve_vk_commitment_accepts_normalized_circuit_id() {
    default_runtime_transaction!(state, block, state_block, stx);

    let vk_id = VerifyingKeyId::new("halo2/ipa", "vk_test");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![1, 2, 3, 4]);
    let commitment = hash_vk(&vk_box);
    let mut rec = VerifyingKeyRecord::new_with_owner(
        1,
        TEST_HALO2_CIRCUIT_FULL_ID,
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pallas",
        [0u8; 32],
        commitment,
    );
    rec.status = ConfidentialStatus::Active;
    rec.gas_schedule_id = Some("halo2_default".to_string());
    rec.key = Some(vk_box);
    stx.world.verifying_keys.insert(vk_id.clone(), rec.clone());
    stx.world
        .verifying_keys_by_circuit
        .insert((rec.circuit_id.clone(), rec.version), vk_id.clone());

    let proof = ProofBox::new("halo2/ipa".into(), Vec::new());
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof, vk_id);
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ALIAS,
        commitment,
        vec![1, 2],
        vec![3, 4],
    );
    let resolved = resolve_vk_commitment(&attachment, Some(&envelope), &stx).unwrap();
    assert_eq!(resolved, Some(commitment));

    let zero_commitment_envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        TEST_HALO2_CIRCUIT_ALIAS,
        [0u8; 32],
        vec![1, 2],
        vec![3, 4],
    );
    assert!(resolve_vk_commitment(&attachment, Some(&zero_commitment_envelope), &stx).is_err());

    let mut aux_envelope = envelope;
    aux_envelope.aux = b"ignored-hint".to_vec();
    assert!(resolve_vk_commitment(&attachment, Some(&aux_envelope), &stx).is_err());
}

#[test]
fn resolve_vk_requires_single_attachment() {
    let state = state_with_default_runtime(World::default());

    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let stx = state_block.transaction();
    let st = crate::state::ElectionState::default();
    let proof = ProofBox::new("halo2/ipa".into(), Vec::new());

    let wrong = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        proof,
        VerifyingKeyId::new("halo2/ipa", "vk_mixed"),
    );
    assert!(resolve_voting_vk(VotingVerifyingKeyRole::Ballot, &st, &wrong, &stx).is_err());
    assert!(resolve_voting_vk(VotingVerifyingKeyRole::Tally, &st, &wrong, &stx).is_err());
}

#[derive(Clone, Copy)]
enum VoteKeyRejection {
    RetiredHalo2,
    GenericStarkRole,
    StarkRoleMismatch,
}

fn assert_vote_key_rejected(case: VoteKeyRejection) {
    default_runtime_transaction!(state, block, state_block, stx);
    let (backend, tag, curve, names, circuits, keys, proof_byte, check_message) = match case {
        VoteKeyRejection::RetiredHalo2 => (
            "halo2/ipa",
            BackendTag::Halo2IpaPasta,
            "pallas",
            ("vk_ballot_ok", "vk_tally_ok"),
            (VOTING_BALLOT_CIRCUIT_ID, VOTING_TALLY_CIRCUIT_ID),
            ([1, 2, 3, 4, 5], [5, 4, 3, 2, 1]),
            (0xaa, 0xaa),
            true,
        ),
        VoteKeyRejection::GenericStarkRole => (
            "stark/fri/sha256-goldilocks",
            BackendTag::Stark,
            "goldilocks",
            ("vk_stark_ballot_ok", "vk_stark_tally_ok"),
            (
                "stark/fri/sha256-goldilocks:vote-ballot",
                "stark/fri/sha256-goldilocks:vote-tally",
            ),
            ([9, 8, 7, 6, 5], [5, 6, 7, 8, 9]),
            (0xbb, 0xbb),
            true,
        ),
        VoteKeyRejection::StarkRoleMismatch => (
            "stark/fri/sha256-goldilocks",
            BackendTag::Stark,
            "goldilocks",
            ("vk_stark_ballot_bad", "vk_stark_tally_bad"),
            (
                "stark/fri/sha256-goldilocks:not-a-ballot-circuit",
                "stark/fri/sha256-goldilocks:not-a-tally-circuit",
            ),
            ([1, 2, 3, 4, 5], [5, 4, 3, 2, 1]),
            (0x11, 0x22),
            false,
        ),
    };
    let make_record = |circuit_id: &str, bytes: [u8; 5]| {
        let key = VerifyingKeyBox::new(backend.into(), bytes.to_vec());
        let mut record = VerifyingKeyRecord::new_with_owner(
            1,
            circuit_id,
            None,
            "test",
            tag,
            curve,
            [0; 32],
            hash_vk(&key),
        );
        record.status = ConfidentialStatus::Active;
        record.vk_len = u32::try_from(key.bytes.len()).unwrap();
        record.key = Some(key);
        record
    };
    let ballot_vk_id = VerifyingKeyId::new(backend, names.0);
    let tally_vk_id = VerifyingKeyId::new(backend, names.1);
    stx.world
        .verifying_keys
        .insert(ballot_vk_id.clone(), make_record(circuits.0, keys.0));
    stx.world
        .verifying_keys
        .insert(tally_vk_id.clone(), make_record(circuits.1, keys.1));
    let election = crate::state::ElectionState {
        vk_ballot: Some(ballot_vk_id.clone()),
        vk_tally: Some(tally_vk_id.clone()),
        ..Default::default()
    };
    let ballot_proof = ProofBox::new(backend.into(), vec![proof_byte.0]);
    let ballot_att = ProofAttachment::new_ref(backend.into(), ballot_proof, ballot_vk_id);
    let ballot_error =
        resolve_voting_vk(VotingVerifyingKeyRole::Ballot, &election, &ballot_att, &stx)
            .unwrap_err();
    let tally_proof = ProofBox::new(backend.into(), vec![proof_byte.1]);
    let tally_att = ProofAttachment::new_ref(backend.into(), tally_proof, tally_vk_id);
    let tally_error =
        resolve_voting_vk(VotingVerifyingKeyRole::Tally, &election, &tally_att, &stx).unwrap_err();
    if check_message {
        assert!(
            ballot_error
                .to_string()
                .contains("ballot verifying key circuit mismatch")
        );
        assert!(
            tally_error
                .to_string()
                .contains("tally verifying key circuit mismatch")
        );
    }
}

#[test]
fn resolve_ballot_and_tally_vk_rejection_matrix() {
    for case in [
        VoteKeyRejection::RetiredHalo2,
        VoteKeyRejection::GenericStarkRole,
        VoteKeyRejection::StarkRoleMismatch,
    ] {
        assert_vote_key_rejected(case);
    }
}

fn bootstrap_alice_account(stx: &mut StateTransaction<'_, '_>) {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    seed_domain_name_lease_tx(&mut stx.world, &ALICE_ID, &domain_id);
    Register::domain(Domain::new(domain_id))
        .execute(&ALICE_ID, stx)
        .unwrap();
    Register::account(new_account_in_domain(&ALICE_ID))
        .execute(&ALICE_ID, stx)
        .unwrap();
}

fn configure_universal_dataspace(stx: &mut StateTransaction<'_, '_>) {
    let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: DataSpaceId::UNIVERSAL,
        alias: "universal".to_string(),
        description: None,
        fault_tolerance: 1,
    }])
    .unwrap();
    stx.nexus.dataspace_catalog = dataspace_catalog.clone();
    stx.world.dataspace_catalog = dataspace_catalog;
}

fn configure_active_test_lanes(stx: &mut StateTransaction<'_, '_>, lane_ids: &[LaneId]) {
    assert!(!lane_ids.is_empty());
    stx.nexus.enabled = true;
    configure_universal_dataspace(stx);
    let lanes = lane_ids
        .iter()
        .map(|lane_id| LaneConfig {
            id: *lane_id,
            alias: format!("lane-{}", lane_id.as_u32()),
            ..LaneConfig::default()
        })
        .collect::<Vec<_>>();
    let lane_count = lane_ids
        .iter()
        .map(|lane_id| lane_id.as_u32())
        .max()
        .and_then(|max_lane_id| NonZeroU32::new(max_lane_id.saturating_add(1)))
        .unwrap();
    let catalog = LaneCatalog::new(lane_count, lanes).unwrap();
    stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&catalog);
    stx.nexus.lane_catalog = catalog;
}

fn test_sccp_ivm_proved_execution_binding() -> crate::state::SccpIvmProvedExecutionBindingV1 {
    crate::state::SccpIvmProvedExecutionBindingV1 {
        contract_artifact_sha256: [0xb1; 32],
        vk_ref: dm_proof::VerifyingKeyId::new("stark/fri/v1", "ivm-execution-v1"),
        vk_version: 1,
        vk_commitment: [0xb2; 32],
        gas_limit: 50_000_000,
        gas_used: 1,
    }
}

fn enable_sccp_recording_for_test(stx: &mut StateTransaction<'_, '_>, lane_id: LaneId) {
    stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());
    stx.nexus.enabled = true;
    stx.current_lane_id = Some(lane_id);
    stx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    stx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);
    if stx.sccp_registry.lanes().is_empty() {
        stx.sccp_registry =
            ValidatedSccpRegistryV1::try_from_wire(test_active_eth_registry()).unwrap();
    }
    let route = stx.sccp_registry.lanes()[0].routes.first().unwrap();
    let settlement_asset_definition_id = route.settlement.asset_definition_id.clone();
    let custody_account_id = route.settlement.custody_account_id.clone();
    if stx.world.account(&ALICE_ID).is_err() {
        Register::account(Account::new(ALICE_ID.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
    if stx.world.account(&custody_account_id).is_err() {
        Register::account(Account::new(custody_account_id.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
    if stx
        .world
        .asset_definition(&settlement_asset_definition_id)
        .is_err()
    {
        Register::asset_definition(
            AssetDefinition::numeric(settlement_asset_definition_id.clone())
                .with_name("xor".to_owned()),
        )
        .execute(&ALICE_ID, stx)
        .unwrap();
    }
    let sender_asset_id = AssetId::new(settlement_asset_definition_id, ALICE_ID.clone());
    if stx.world.asset(&sender_asset_id).is_err() {
        Mint::asset_quantity(1_000_000_u64, sender_asset_id)
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
    let governance_permission =
        Permission::from(executor_permission::sccp::CanManageSccpGovernance);
    if !has_permission(&stx.world, &ALICE_ID, super::CAN_MANAGE_SCCP_GOVERNANCE) {
        Grant::account_permission(governance_permission, ALICE_ID.clone())
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
}

fn seed_sccp_test_tx_call_hash(stx: &mut StateTransaction<'_, '_>, byte: u8) {
    assert_ne!(byte, 0, "SCCP test transaction hash seed must be nonzero");
    stx.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn sccp_test_settlement_ids(stx: &StateTransaction<'_, '_>) -> (AssetDefinitionId, AccountId) {
    let route = stx.sccp_registry.lanes()[0].routes.first().unwrap();
    let asset = route.settlement.asset_definition_id.clone();
    let custody = route.settlement.custody_account_id.clone();
    (asset, custody)
}

fn sccp_test_transfer_quantity() -> Quantity {
    "0.000000007".parse().unwrap()
}

fn sccp_asset_balance(stx: &StateTransaction<'_, '_>, asset_id: &AssetId) -> Quantity {
    stx.world
        .asset(asset_id)
        .map(|asset| asset.value().clone().into_inner())
        .unwrap_or_else(|_| Quantity::zero())
}

fn maybe_sccp_asset_transfer_control_store(
    stx: &StateTransaction<'_, '_>,
    account_id: &AccountId,
) -> Option<AssetTransferControlStoreV1> {
    let metadata_key: Name = ASSET_TRANSFER_CONTROL_METADATA_KEY.parse().unwrap();
    stx.world
        .account(account_id)
        .ok()?
        .metadata()
        .get(&metadata_key)
        .cloned()
        .map(|raw| {
            raw.try_into_any_norito::<AssetTransferControlStoreV1>()
                .unwrap()
        })
}

fn sccp_asset_transfer_control_store(
    stx: &StateTransaction<'_, '_>,
    account_id: &AccountId,
) -> AssetTransferControlStoreV1 {
    maybe_sccp_asset_transfer_control_store(stx, account_id).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SccpOutboundMutationSnapshot {
    pending: BTreeMap<SccpOutboundMessageKeyV1, SccpOutboundPendingMessageRecordV1>,
    locators: BTreeMap<[u8; 32], SccpOutboundMessageKeyV1>,
    ordered_index: BTreeSet<SccpOutboundMessageIndexKeyV1>,
    terminal: BTreeMap<SccpOutboundMessageKeyV1, SccpOutboundProofRecordV1>,
    usage: SccpOutboundPendingUsageV1,
    sender_balance: Quantity,
    custody_balance: Quantity,
}

fn sccp_outbound_mutation_snapshot(
    stx: &StateTransaction<'_, '_>,
    sender: &AccountId,
) -> SccpOutboundMutationSnapshot {
    let (settlement_asset, custody) = sccp_test_settlement_ids(stx);
    let sender_asset = AssetId::new(settlement_asset.clone(), sender.clone());
    let custody_asset = AssetId::new(settlement_asset, custody);
    SccpOutboundMutationSnapshot {
        pending: stx
            .world
            .sccp_outbound_pending_messages
            .iter()
            .map(|(key, record)| (*key, record.clone()))
            .collect(),
        locators: stx
            .world
            .sccp_outbound_message_locator
            .iter()
            .map(|(message_id, key)| (*message_id, *key))
            .collect(),
        ordered_index: stx
            .world
            .sccp_outbound_message_index
            .iter()
            .map(|(key, ())| *key)
            .collect(),
        terminal: stx
            .world
            .sccp_outbound_proofs
            .iter()
            .map(|(key, record)| (*key, *record))
            .collect(),
        usage: *stx.world.sccp_outbound_pending_usage.get(),
        sender_balance: sccp_asset_balance(stx, &sender_asset),
        custody_balance: sccp_asset_balance(stx, &custody_asset),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SccpInboundMutationSnapshot {
    verifier_work: (
        crate::state::SccpVerifierWorkV1,
        crate::state::SccpVerifierWorkV1,
    ),
    custody_balance: Quantity,
    recipient_balance: Quantity,
    holders: Option<BTreeSet<AccountId>>,
    assets: Option<BTreeSet<AssetId>>,
    nonzero_holders: Option<BTreeSet<AccountId>>,
    proofs: BTreeMap<ProofId, ProofRecord>,
    proofs_by_status: BTreeMap<ProofStatus, BTreeSet<ProofId>>,
    proof_tags: BTreeMap<ProofId, Vec<[u8; 4]>>,
    proofs_by_tag: BTreeMap<[u8; 4], Vec<ProofId>>,
    inbound: BTreeMap<SccpInboundMessageKeyV1, SccpInboundMessageRecordV1>,
    high_water: BTreeMap<SccpInboundAnchorHighWaterKeyV1, u64>,
    receipt_markers: BTreeSet<[u8; 32]>,
    transfer_transcripts: usize,
    custody_transfer_controls: Option<AssetTransferControlStoreV1>,
    events: Vec<Arc<DataEvent>>,
}

fn sccp_inbound_mutation_snapshot(
    stx: &StateTransaction<'_, '_>,
    settlement_asset: &AssetDefinitionId,
    custody: &AccountId,
    recipient: &AccountId,
) -> SccpInboundMutationSnapshot {
    let custody_asset = AssetId::new(settlement_asset.clone(), custody.clone());
    let recipient_asset = AssetId::new(settlement_asset.clone(), recipient.clone());
    SccpInboundMutationSnapshot {
        verifier_work: stx.sccp_verifier_work_for_testing(),
        custody_balance: sccp_asset_balance(stx, &custody_asset),
        recipient_balance: sccp_asset_balance(stx, &recipient_asset),
        holders: stx
            .world
            .asset_definition_holders
            .get(settlement_asset)
            .cloned(),
        assets: stx
            .world
            .asset_definition_assets
            .get(settlement_asset)
            .cloned(),
        nonzero_holders: stx
            .world
            .asset_definition_nonzero_holders
            .get(settlement_asset)
            .cloned(),
        proofs: stx
            .world
            .proofs
            .iter()
            .map(|(id, record)| (id.clone(), record.clone()))
            .collect(),
        proofs_by_status: stx
            .world
            .proofs_by_status
            .iter()
            .map(|(status, ids)| (*status, ids.clone()))
            .collect(),
        proof_tags: stx
            .world
            .proof_tags
            .iter()
            .map(|(id, tags)| (id.clone(), tags.clone()))
            .collect(),
        proofs_by_tag: stx
            .world
            .proofs_by_tag
            .iter()
            .map(|(tag, ids)| (*tag, ids.clone()))
            .collect(),
        inbound: stx
            .world
            .sccp_inbound_messages
            .iter()
            .map(|(key, record)| (*key, *record))
            .collect(),
        high_water: stx
            .world
            .sccp_inbound_anchor_high_water
            .iter()
            .map(|(key, height)| (*key, *height))
            .collect(),
        receipt_markers: stx.bridge_receipt_proofs_available_in_tx.clone(),
        transfer_transcripts: stx.pending_transfer_transcript_count_for_testing(),
        custody_transfer_controls: maybe_sccp_asset_transfer_control_store(stx, custody),
        events: stx.world.internal_event_buf.clone(),
    }
}

fn assert_sccp_transfer_balances(
    after: &SccpInboundMutationSnapshot,
    before: &SccpInboundMutationSnapshot,
) {
    let amount = sccp_test_transfer_quantity();
    assert_eq!(
        after.custody_balance,
        before.custody_balance.checked_sub(&amount).unwrap()
    );
    assert_eq!(
        after.recipient_balance,
        before.recipient_balance.checked_add(&amount).unwrap()
    );
}

fn exact_sccp_fixture_sender(fixture: &iroha_sccp::SccpExactOutboundTestFixtureV1) -> AccountId {
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &fixture.bundle.payload;
    let literal = core::str::from_utf8(&transfer.sender).unwrap();
    AccountAddress::parse_encoded(literal, Some(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1))
        .unwrap()
        .to_account_id()
        .unwrap()
}

fn fund_sccp_sender_for_test(stx: &mut StateTransaction<'_, '_>, sender: &AccountId) {
    if stx.world.account(sender).is_err() {
        Register::account(Account::new(sender.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
    let (settlement_asset, _) = sccp_test_settlement_ids(stx);
    let sender_asset = AssetId::new(settlement_asset, sender.clone());
    if stx.world.asset(&sender_asset).is_err() {
        Mint::asset_quantity(1_000_000_u64, sender_asset)
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
}

fn store_exact_sccp_finality_for_test(
    kura: &Kura,
    fixture: &iroha_sccp::SccpExactOutboundTestFixtureV1,
) -> (
    iroha_sccp::SccpExactOutboundTestFixtureV1,
    iroha_sccp::TairaBridgeFinalityProofV1,
) {
    let provisional_finality =
        iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof).unwrap();
    let instruction =
        test_record_sccp_message(canonical_test_sccp_payload_bytes(&fixture.bundle.payload));
    assert_eq!(instruction.context, fixture.bundle.commitment.context);
    let executable = Executable::IvmProved(IvmProved {
        bytecode: IvmBytecode::from_compiled(vec![0x01, 0x02, 0x03]),
        overlay: vec![InstructionBox::from(instruction)].into(),
        events_commitment: Hash::new(b"SCCP retention lifecycle events"),
        gas_policy_commitment: Hash::new(b"SCCP retention lifecycle gas"),
    });
    let transaction = TransactionBuilder::new(
        iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(executable)
    .sign(ALICE_KEYPAIR.private_key());
    let entry_hash = transaction.hash_as_entrypoint();
    let template_header = provisional_finality.block_header;
    let mut provisional_header = BlockHeader::new(
        template_header.height(),
        template_header.prev_block_hash(),
        None,
        None,
        u64::try_from(template_header.creation_time().as_millis()).unwrap(),
        template_header.view_change_index(),
    );
    provisional_header.set_sccp_commitment_root(template_header.sccp_commitment_root());
    let signature = BlockSignature::new(
        0,
        SignatureOf::try_from_hash(ALICE_KEYPAIR.private_key(), provisional_header.hash()).unwrap(),
    );
    let mut block = SignedBlock::presigned(signature, provisional_header, vec![transaction]);
    block
        .set_transaction_results(
            Vec::new(),
            &[entry_hash],
            vec![TransactionResultInner::Ok(DataTriggerSequence::default())],
        )
        .unwrap();
    assert!(
        provisional_finality
            .finality_artifact
            .validate_for_header(&block.header())
            .is_err()
    );
    let signature = BlockSignature::new(
        0,
        SignatureOf::try_from_hash(ALICE_KEYPAIR.private_key(), block.hash()).unwrap(),
    );
    block
        .replace_signatures([signature].into_iter().collect())
        .unwrap();
    block
        .signatures()
        .next()
        .unwrap()
        .signature()
        .verify_hash(ALICE_KEYPAIR.public_key(), block.hash())
        .unwrap();
    crate::bridge::validate_sccp_commitment_root_for_signed_block(&block).unwrap();

    let fixture = fixture.with_finalized_block(&block, None);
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
    kura.persist_block_with_retained_archive_for_tests(&Arc::new(block))
        .unwrap();
    let _receipt = kura
        .store_v2_finality_artifact(&finality.finality_artifact)
        .unwrap();
    (fixture, finality)
}

fn configure_native_sccp_settlement_for_test(
    stx: &mut StateTransaction<'_, '_>,
    registry: Arc<ValidatedSccpRegistryV1>,
    asset_spec: NumericSpec,
    custody_amount: Quantity,
) -> (AssetDefinitionId, AccountId) {
    *stx.world.sccp_registry.get_mut() = registry.to_wire();
    stx.sccp_registry = registry;
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);
    stx.zk.max_proof_size_bytes = 32 * 1024 * 1024;
    let (asset, custody) = sccp_test_settlement_ids(stx);
    for account in [ALICE_ID.clone(), custody.clone()] {
        if stx.world.account(&account).is_err() {
            Register::account(Account::new(account))
                .execute(&ALICE_ID, stx)
                .unwrap();
        }
    }
    if stx.world.asset_definition(&asset).is_err() {
        Register::asset_definition(
            AssetDefinition::new(asset.clone(), asset_spec).with_name("xor".to_owned()),
        )
        .execute(&ALICE_ID, stx)
        .unwrap();
    }
    if !custody_amount.is_zero() {
        Mint::asset_quantity(custody_amount, AssetId::new(asset.clone(), custody.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
    }
    (asset, custody)
}

fn native_transfer_settlement_fixture(
    stx: &mut StateTransaction<'_, '_>,
    nonce: u64,
    asset_spec: NumericSpec,
    custody_amount: Quantity,
) -> (
    BridgeProof,
    iroha_sccp::ValidatedSccpNativeInboundMessageV1,
    AssetDefinitionId,
    AccountId,
) {
    let (proof, native, registry) = native_ethereum_bridge_proof_for_payload_for_test(
        sccp_native_inbound_transfer_payload_for_test(nonce, 7),
    );
    let (asset, custody) =
        configure_native_sccp_settlement_for_test(stx, registry, asset_spec, custody_amount);
    (proof, native, asset, custody)
}

fn shield_fixture(
    balance_policy: AssetBalancePolicy,
    account_uaid: Option<UniversalAccountId>,
    bindings: &[(UniversalAccountId, DataSpaceId)],
    balances: &[(AssetBalanceScope, u64)],
) -> (State, AssetDefinitionId, Vec<AssetId>) {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let account = new_account_in_domain(&ALICE_ID)
        .with_uaid(account_uaid)
        .build(&ALICE_ID);
    let asset_def_id = AssetDefinitionId::new(domain_id.clone(), "ticket".parse().unwrap());
    let mut asset_definition = AssetDefinition::numeric(asset_def_id.clone())
        .with_name(asset_def_id.name().to_string())
        .with_balance_scope_policy(balance_policy)
        .confidential_policy(AssetConfidentialPolicy::convertible())
        .build(&ALICE_ID);
    asset_definition.total_quantity = balances
        .iter()
        .fold(Quantity::zero(), |total, (_, amount)| {
            total.checked_add(&Quantity::from(*amount)).unwrap()
        });
    let asset_ids: Vec<_> = balances
        .iter()
        .map(|(scope, _)| AssetId::with_scope(asset_def_id.clone(), ALICE_ID.clone(), *scope))
        .collect();
    let assets: Vec<_> = asset_ids
        .iter()
        .zip(balances.iter())
        .map(|(asset_id, (_, amount))| Asset::new(asset_id.clone(), Quantity::from(*amount)))
        .collect();
    let mut world = World::with_assets([domain], [account], [asset_definition], assets, []);
    world.zk_assets.insert(asset_def_id.clone(), {
        let mut state = crate::state::ZkAssetState::default();
        state.mode = dm_isi::zk::ZkAssetMode::Hybrid;
        state.allow_shield = true;
        state
    });

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new(world, kura, query_handle);
    let mut grouped: BTreeMap<
        UniversalAccountId,
        crate::nexus::space_directory::UaidDataspaceBindings,
    > = BTreeMap::new();
    for (uaid, dataspace) in bindings {
        grouped
            .entry(*uaid)
            .or_default()
            .bind_account(*dataspace, ALICE_ID.clone());
    }
    for (uaid, bindings) in grouped {
        state.world.uaid_accounts.insert(uaid, ALICE_ID.clone());
        state.world.uaid_dataspaces.insert(uaid, bindings);
    }
    (state, asset_def_id, asset_ids)
}

fn shield_amount(
    stx: &mut StateTransaction<'_, '_>,
    asset_def_id: &AssetDefinitionId,
    amount: u128,
) -> Result<(), InstructionExecutionError> {
    shield_amount_with_payload(
        stx,
        asset_def_id,
        amount,
        valid_confidential_encrypted_payload_for_tests(),
    )
}

fn shield_amount_with_payload(
    stx: &mut StateTransaction<'_, '_>,
    asset_def_id: &AssetDefinitionId,
    amount: u128,
    enc_payload: dm_confidential::ConfidentialEncryptedPayload,
) -> Result<(), InstructionExecutionError> {
    dm_isi::zk::Shield::new(
        asset_def_id.clone(),
        ALICE_ID.clone(),
        amount,
        [3; 32],
        enc_payload,
    )
    .execute(&ALICE_ID, stx)
}

fn valid_confidential_encrypted_payload_for_tests() -> dm_confidential::ConfidentialEncryptedPayload
{
    dm_confidential::ConfidentialEncryptedPayload::new([0x07; 32], [0x08; 24], vec![0x09, 0x0A])
}

fn quantity_balance(stx: &StateTransaction<'_, '_>, asset_id: &AssetId) -> Quantity {
    stx.world.assets.get(asset_id).unwrap().as_ref().clone()
}

fn commitment_count(stx: &StateTransaction<'_, '_>, asset_def_id: &AssetDefinitionId) -> usize {
    stx.world
        .zk_assets
        .get(asset_def_id)
        .map_or(0, |state| state.commitments.len())
}
