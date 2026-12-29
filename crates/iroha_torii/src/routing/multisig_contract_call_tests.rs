use super::*;
fn manifest_with_entrypoints(
    entrypoints: Option<Vec<manifest::EntrypointDescriptor>>,
) -> manifest::ContractManifest {
    manifest::ContractManifest {
        seiyaku_name: None,
        code_hash: None,
        abi_hash: None,
        compiler_fingerprint: Some("torii-multisig-tests".to_owned()),
        features_bitmap: Some(0),
        access_set_hints: None,
        entrypoints,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    }
}
#[test]
fn implicit_contract_gas_limit_covers_strict_argument_admission_floor() {
    assert!(DEFAULT_CONTRACT_ARGUMENT_GAS_LIMIT > 1_048_752);
}
fn sample_account_id() -> iroha_data_model::account::AccountId {
    checked_multisig_contract_account_id(0xea)
}
fn checked_multisig_contract_account_id(seed: u8) -> iroha_data_model::account::AccountId {
    iroha_data_model::account::AccountId::new(
        super::checked_routing_fixture_keypair(
            seed,
            iroha_crypto::Algorithm::Ed25519,
            "multisig contract test fixture",
        )
        .public_key()
        .clone(),
    )
}
#[test]
fn contract_runtime_permission_target_is_exactly_bound_to_instance_and_selector() {
    let authority = sample_account_id();
    let first = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &authority,
        1,
        iroha_data_model::nexus::DataSpaceId::new(10),
    )
    .unwrap();
    let second = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &authority,
        2,
        iroha_data_model::nexus::DataSpaceId::new(10),
    )
    .unwrap();
    let expected =
        exact_contract_permission_target(&first, "apply_freeze", "CanInvokeContractEntrypoint");
    assert_ne!(
        expected,
        exact_contract_permission_target(&first, "apply_limits", "CanInvokeContractEntrypoint",),
    );
    assert_ne!(
        expected,
        exact_contract_permission_target(&second, "apply_freeze", "CanInvokeContractEntrypoint",),
    );
    assert_ne!(
        expected,
        iroha_data_model::permission::Permission::new(
            "CanInvokeContractEntrypoint".to_owned(),
            IrohaJson::new(()),
        ),
    );
}
#[test]
fn trigger_id_derivation_is_stable_and_sensitive_to_input() {
    let multisig = sample_account_id();
    let code_hash = Hash::new(b"code-hash".to_vec());
    let payload = IrohaJson::new(norito::json!({ "n": 1 }));
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &multisig,
        0,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let first = derive_multisig_contract_call_trigger_id(
        &multisig,
        &contract_address,
        "main",
        Some(&payload),
        &code_hash,
    )
    .unwrap();
    let second = derive_multisig_contract_call_trigger_id(
        &multisig,
        &contract_address,
        "main",
        Some(&payload),
        &code_hash,
    )
    .unwrap();
    assert_eq!(first, second);
    let changed = derive_multisig_contract_call_trigger_id(
        &multisig,
        &contract_address,
        "alternate",
        Some(&payload),
        &code_hash,
    )
    .unwrap();
    assert_ne!(first, changed);
}
#[test]
fn multisig_contract_call_instruction_envelope_hashes_deterministically() {
    let multisig = sample_account_id();
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &multisig,
        0,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let manifest = manifest_with_entrypoints(Some(vec![manifest::EntrypointDescriptor {
        name: "main".to_owned(),
        kind: manifest::EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: Some("CanInvokeContractEntrypoint".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }]));
    let code_hash = Hash::new(b"code-hash".to_vec());
    let payload = IrohaJson::new(norito::json!({ "invoice_id": "INV-1" }));
    let (instructions, instructions_hash) = build_multisig_contract_call_instructions(
        &multisig,
        &contract_address,
        None,
        "main",
        Some(&payload),
        None,
        &manifest,
        &code_hash,
    )
    .unwrap();
    assert_eq!(instructions.len(), 2);
    assert_eq!(instructions_hash, HashOf::new(&instructions));
    let execute_trigger = instructions[1]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        .unwrap();
    assert_eq!(execute_trigger.args, payload);
}
#[test]
fn canonical_quantity_string_rejects_signed_and_noncanonical_payloads() {
    assert_eq!(
        canonical_quantity_string(&norito::json!("1.25"), false).as_deref(),
        Some("1.25")
    );
    assert_eq!(
        canonical_quantity_string(&norito::json!("0"), true).as_deref(),
        Some("0")
    );
    let oversized = Value::from("9".repeat(200));
    for hostile in [
        norito::json!("-1"),
        norito::json!("+1"),
        norito::json!("01"),
        norito::json!("1.0"),
        norito::json!(1),
        oversized,
    ] {
        assert!(canonical_quantity_string(&hostile, false).is_none());
    }
    assert!(canonical_quantity_string(&norito::json!("0"), false).is_none());
}
#[test]
fn multisig_contract_call_intent_requires_exact_canonical_envelope() {
    let multisig = sample_account_id();
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &multisig,
        7,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let manifest = manifest_with_entrypoints(Some(
        [
            "apply_freeze",
            "apply_limits",
            "create_mint_request",
            "finalize_mint_request",
            "cancel_mint_request",
            "swap",
        ]
        .into_iter()
        .map(|name| manifest::EntrypointDescriptor {
            name: name.to_owned(),
            kind: manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanInvokeContractEntrypoint".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        })
        .collect(),
    ));
    let code_hash = Hash::new(b"strict-control-intent");
    let canonical_alias: iroha_data_model::smart_contract::ContractAlias =
        "apps_freeze::hbl.sbp".parse().unwrap();
    let account = multisig.to_string();
    let asset_definition =
        test_asset_definition_literal_from_hex("550e8400e29b41d4a7164466554400aa");
    let payload = IrohaJson::new(norito::json!({
        "change_id": "freeze_1",
        "account": account,
        "asset_definition": asset_definition,
        "reason": "risk review",
        "frozen": true,
    }));
    let build = |alias: &iroha_data_model::smart_contract::ContractAlias,
                 entrypoint: &str,
                 payload: &IrohaJson| {
        build_multisig_contract_call_instructions(
            &multisig,
            &contract_address,
            Some(alias),
            entrypoint,
            Some(payload),
            None,
            &manifest,
            &code_hash,
        )
        .unwrap()
        .0
    };
    let proposal = |instructions| {
        iroha_executor_data_model::isi::multisig::MultisigProposalValue::new(
            instructions,
            1,
            2,
            BTreeSet::new(),
            None,
        )
    };
    let canonical_instructions = build(&canonical_alias, "apply_freeze", &payload);
    let canonical_register = canonical_instructions[0]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::RegisterBox>()
        .and_then(|register| match register {
            iroha_data_model::isi::RegisterBox::Trigger(register) => Some(register.object()),
            _ => None,
        })
        .unwrap();
    let canonical_execute = canonical_instructions[1]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        .unwrap();
    assert_eq!(canonical_register.id(), &canonical_execute.trigger);
    assert_eq!(
        canonical_register.action().repeats(),
        iroha_data_model::trigger::action::Repeats::Exactly(1)
    );
    assert_eq!(canonical_register.action().authority(), &multisig);
    let expected_filter =
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(canonical_register.id().clone())
            .under_authority(multisig.clone());
    assert!(matches!(
        canonical_register.action().filter(),
        iroha_data_model::events::EventFilterBox::ExecuteTrigger(filter)
            if filter == &expected_filter
    ));
    let iroha_data_model::transaction::Executable::ContractCall(canonical_invocation) =
        canonical_register.action().executable()
    else {
        panic!("canonical trigger must contain one contract invocation")
    };
    assert_eq!(canonical_invocation.entrypoint, "apply_freeze");
    assert_eq!(canonical_invocation.contract_address, contract_address);
    assert_eq!(
        multisig_metadata_string(canonical_register.action().metadata(), "contract_alias")
            .as_deref(),
        Some("apps_freeze::hbl.sbp")
    );
    assert_eq!(
        multisig_metadata_string(
            canonical_register.action().metadata(),
            "contract_entrypoint"
        )
        .as_deref(),
        Some("apply_freeze")
    );
    assert_eq!(
        multisig_metadata_string(canonical_register.action().metadata(), "contract_address"),
        Some(contract_address.to_string())
    );
    assert_eq!(
        multisig_metadata_json(canonical_register.action().metadata(), "contract_payload"),
        canonical_execute
            .args
            .try_into_any_norito::<norito::json::Value>()
            .ok(),
    );
    let canonical_payload = canonical_execute
        .args
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    let canonical_object = canonical_payload.as_object().unwrap();
    assert!(json_object_has_exact_keys(
        canonical_object,
        &[
            "change_id",
            "account",
            "asset_definition",
            "reason",
            "frozen",
        ]
    ));
    assert_eq!(
        required_canonical_name_string(canonical_object, "change_id").as_deref(),
        Some("freeze_1")
    );
    assert_eq!(
        required_canonical_account_id_string(canonical_object, "account").as_deref(),
        Some(account.as_str())
    );
    assert_eq!(
        required_canonical_asset_definition_id_string(canonical_object, "asset_definition")
            .as_deref(),
        Some(asset_definition.as_str())
    );
    assert_eq!(
        required_nonempty_json_string(canonical_object, "reason").as_deref(),
        Some("risk review")
    );
    assert_eq!(
        canonical_object.get("frozen").and_then(Value::as_bool),
        Some(true)
    );
    let canonical = proposal(canonical_instructions);
    let typed = strict_multisig_contract_call_intent(&multisig, &canonical).unwrap();
    assert_eq!(typed.operation_type, "FREEZE");
    let intent = typed
        .intent
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(
        intent["contract_alias"].as_str(),
        Some("apps_freeze::hbl.sbp")
    );
    assert_eq!(intent["contract_entrypoint"].as_str(), Some("apply_freeze"));
    assert_eq!(intent["change_id"].as_str(), Some("freeze_1"));
    assert_eq!(intent["frozen"].as_bool(), Some(true));
    assert_eq!(intent.as_object().unwrap().len(), 7);
    let mint_alias: iroha_data_model::smart_contract::ContractAlias =
        "apps_mint_request::sbp".parse().unwrap();
    let mint_payload = IrohaJson::new(norito::json!({
        "proposal_id": "mint_1",
        "amount": "125",
    }));
    let mint_instructions = build(&mint_alias, "create_mint_request", &mint_payload);
    let mint_typed =
        strict_multisig_contract_call_intent(&multisig, &proposal(mint_instructions)).unwrap();
    assert_eq!(mint_typed.operation_type, "MINT_REQUEST");
    let mint_intent = mint_typed
        .intent
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(mint_intent["proposal_id"].as_str(), Some("mint_1"));
    assert_eq!(mint_intent["amount"].as_str(), Some("125"));
    assert_eq!(mint_intent.as_object().unwrap().len(), 4);
    let issuance_alias: iroha_data_model::smart_contract::ContractAlias =
        "pkdeploy_issuance_swap_sbp::sbp".parse().unwrap();
    let issuance_payload = IrohaJson::new(norito::json!({
        "swap_id": "swap_1",
        "pkr_amount": "7600",
        "treasury_amount": "100",
    }));
    let issuance = strict_multisig_contract_call_intent(
        &multisig,
        &proposal(build(&issuance_alias, "swap", &issuance_payload)),
    )
    .unwrap();
    assert_eq!(issuance.operation_type, "ISSUANCE_SWAP");
    let issuance_intent = issuance
        .intent
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(issuance_intent["swap_id"].as_str(), Some("swap_1"));
    assert_eq!(issuance_intent["pkr_amount"].as_str(), Some("7600"));
    assert_eq!(issuance_intent["treasury_amount"].as_str(), Some("100"));
    assert_eq!(issuance_intent.as_object().unwrap().len(), 5,);
    for invalid_amount in [
        norito::json!(7600),
        norito::json!(9_007_199_254_740_993_u64),
        norito::json!("07600"),
        norito::json!("-1"),
        norito::json!("0"),
    ] {
        let payload = IrohaJson::new(norito::json!({
            "swap_id": "swap_bad_amount",
            "pkr_amount": invalid_amount,
            "treasury_amount": "100",
        }));
        assert!(
            strict_multisig_contract_call_intent(
                &multisig,
                &proposal(build(&issuance_alias, "swap", &payload)),
            )
            .is_none(),
        );
    }
    let invalid_treasury_amount = IrohaJson::new(norito::json!({
        "swap_id": "swap_bad_treasury_amount",
        "pkr_amount": "7600",
        "treasury_amount": 100,
    }));
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&issuance_alias, "swap", &invalid_treasury_amount,)),
        )
        .is_none(),
    );
    let noncanonical_swap_id = IrohaJson::new(norito::json!({
        "swap_id": " swap_1",
        "pkr_amount": "7600",
        "treasury_amount": "100",
    }));
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&issuance_alias, "swap", &noncanonical_swap_id,)),
        )
        .is_none(),
    );
    let extra_field = IrohaJson::new(norito::json!({
        "swap_id": "swap_extra",
        "pkr_amount": "7600",
        "treasury_amount": "100",
        "vault_account_id": account,
    }));
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&issuance_alias, "swap", &extra_field)),
        )
        .is_none(),
    );
    let wrong_issuance_alias: iroha_data_model::smart_contract::ContractAlias =
        "pkdeploy_issuance_swap_sbp::cbuae".parse().unwrap();
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&wrong_issuance_alias, "swap", &issuance_payload,)),
        )
        .is_none(),
    );
    for noncanonical_amount in [
        norito::json!(125),
        norito::json!(9_007_199_254_740_993_u64),
        norito::json!("0125"),
        norito::json!("-1"),
        norito::json!("0"),
    ] {
        let payload = IrohaJson::new(norito::json!({
            "proposal_id": "mint_bad_amount",
            "amount": noncanonical_amount,
        }));
        assert!(
            strict_multisig_contract_call_intent(
                &multisig,
                &proposal(build(&mint_alias, "create_mint_request", &payload)),
            )
            .is_none(),
        );
    }
    let limits_alias: iroha_data_model::smart_contract::ContractAlias =
        "apps_limits_update::hbl.sbp".parse().unwrap();
    let canonical_limits = IrohaJson::new(norito::json!({
        "change_id": "limits_1",
        "account": account,
        "asset_definition": asset_definition,
        "reason": "risk policy",
        "daily_transfer_cap": "9007199254740993",
        "offline_spend_cap": null,
    }));
    let limits = strict_multisig_contract_call_intent(
        &multisig,
        &proposal(build(&limits_alias, "apply_limits", &canonical_limits)),
    )
    .unwrap();
    let limits_intent = limits
        .intent
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(
        limits_intent["daily_transfer_cap"].as_str(),
        Some("9007199254740993")
    );
    assert!(limits_intent["offline_spend_cap"].is_null());
    for invalid_cap in [norito::json!(10), norito::json!("01"), norito::json!("-1")] {
        let payload = IrohaJson::new(norito::json!({
            "change_id": "limits_bad_cap",
            "account": account,
            "asset_definition": asset_definition,
            "reason": "risk policy",
            "daily_transfer_cap": invalid_cap,
            "offline_spend_cap": null,
        }));
        assert!(
            strict_multisig_contract_call_intent(
                &multisig,
                &proposal(build(&limits_alias, "apply_limits", &payload)),
            )
            .is_none(),
        );
    }
    let wrong_scope: iroha_data_model::smart_contract::ContractAlias =
        "apps_freeze::cbuae".parse().unwrap();
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&wrong_scope, "apply_freeze", &payload)),
        )
        .is_none()
    );
    let malformed = IrohaJson::new(norito::json!({
        "change_id": "freeze_1",
        "account": account,
        "asset_definition": asset_definition,
        "reason": "risk review",
        "frozen": true,
        "spoofed_operation_type": "LIMITS_UPDATE",
    }));
    assert!(
        strict_multisig_contract_call_intent(
            &multisig,
            &proposal(build(&canonical_alias, "apply_freeze", &malformed)),
        )
        .is_none()
    );
    let mut mismatched = build(&canonical_alias, "apply_freeze", &payload);
    let trigger_id = mismatched[1]
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        .unwrap()
        .trigger
        .clone();
    mismatched[1] = iroha_data_model::isi::ExecuteTrigger::new(trigger_id)
        .with_args(IrohaJson::new(norito::json!({
            "change_id": "spoof",
            "account": account,
            "asset_definition": asset_definition,
            "reason": "spoof",
            "frozen": false,
        })))
        .into();
    assert!(strict_multisig_contract_call_intent(&multisig, &proposal(mismatched)).is_none());
}
#[test]
fn contract_call_metadata_excludes_retired_fee_fields() {
    let manifest = manifest::ContractManifest {
        seiyaku_name: None,
        code_hash: None,
        abi_hash: None,
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    };
    let contract_address: iroha_data_model::smart_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .unwrap();
    let metadata = build_contract_call_metadata(
        &manifest,
        &contract_address,
        &Hash::prehashed([0xab_u8; 32]),
        None,
        Some("create_mint_request"),
        Some(&IrohaJson::new(norito::json!({ "amount": 7 }))),
    );
    assert_eq!(metadata.iter().count(), 4);
    assert!(metadata.get("gov_contract_address").is_none());
    assert!(metadata.get("contract_address").is_some());
    assert!(metadata.get("contract_code_hash").is_some());
    assert!(metadata.get("contract_entrypoint").is_some());
    assert!(metadata.get("contract_payload").is_some());
    assert!(metadata.get("gas_asset_id").is_none());
    assert!(metadata.get("fee_sponsor").is_none());
    assert!(metadata.get("gas_limit").is_none());
}
#[test]
fn multisig_propose_metadata_includes_normalized_memo() {
    assert_eq!(
        normalize_transaction_memo(Some("  QR invoice 42  ".to_owned())).as_deref(),
        Some("QR invoice 42")
    );
    assert!(normalize_transaction_memo(Some("  ".to_owned())).is_none());
    assert!(normalize_transaction_memo(None).is_none());
    let metadata = build_multisig_propose_metadata(Some("QR invoice 42"));
    let json = metadata_to_json(&metadata);
    assert!(json.get("fee_sponsor").is_none());
    assert_eq!(json["memo"].as_str(), Some("QR invoice 42"));
}
#[test]
fn multisig_scaffold_injects_canonical_fee_marker_before_proposal_hashing() {
    use iroha_data_model::{
        Level,
        isi::{InstructionBox, Log},
        validation_fee::ValidationFeeMultisigMarkerV1,
    };
    let mut instructions = vec![
        InstructionBox::from(Log::new(Level::INFO, "principal".to_owned())),
        InstructionBox::from(Log::new(Level::INFO, "fee".to_owned())),
    ];
    let unmarked_hash = HashOf::new(&instructions);
    append_canonical_multisig_validation_fee_marker(
        &mut instructions,
        Some(&(1, "ab".repeat(32), Some(1), None)),
    )
    .unwrap();
    let marker = ValidationFeeMultisigMarkerV1::parse_instruction(instructions.last().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(marker.policy_version, 1);
    assert_eq!(marker.policy_hash, [0xabu8; 32]);
    assert_eq!(marker.instruction_index, 1);
    assert_eq!(marker.transfer_entry_index, None);
    let marked_hash = HashOf::new(&instructions);
    assert_ne!(marked_hash, unmarked_hash);
    let mut tampered = instructions.clone();
    *tampered.last_mut().unwrap() =
        ValidationFeeMultisigMarkerV1::new(1, [0xabu8; 32], 0, None).into_instruction();
    assert_ne!(HashOf::new(&tampered), marked_hash);
    let err = append_canonical_multisig_validation_fee_marker(
        &mut instructions,
        Some(&(1, "ab".repeat(32), Some(1), None)),
    )
    .unwrap_err();
    assert!(err.to_string().contains("must not supply a top-level"));
}
