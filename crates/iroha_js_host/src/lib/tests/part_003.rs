#[test]
fn governance_persist_council_instruction_json_roundtrip() {
    let member = sample_account("wonderland");
    let instruction: InstructionBox = Box::new(PersistCouncilForEpoch {
        epoch: 10,
        members: vec![member.clone()],
        alternates: vec![member.clone()],
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction)
        .expect("serialize PersistCouncilForEpoch instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("PersistCouncilForEpoch"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize PersistCouncilForEpoch");
    assert_eq!(reconstructed, instruction);

    let member_json = json_value
        .as_object()
        .unwrap()
        .get("PersistCouncilForEpoch")
        .and_then(|value| value.get("members"))
        .and_then(|value| value.as_array())
        .and_then(|arr| arr.first())
        .and_then(|value| value.as_str())
        .expect("member string present");
    assert_eq!(member_json, account_json_literal(&member));
}

#[test]
fn governance_submit_agenda_proposal_instruction_json_roundtrip() {
    let instruction: InstructionBox = Box::new(SubmitAgendaProposal {
        proposal: sample_agenda_proposal(),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction)
        .expect("serialize SubmitAgendaProposal instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("SubmitAgendaProposal"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize SubmitAgendaProposal");
    assert_eq!(reconstructed, instruction);

    let proposal_id = json_value
        .as_object()
        .unwrap()
        .get("SubmitAgendaProposal")
        .and_then(|value| value.get("proposal"))
        .and_then(|value| value.get("proposal_id"))
        .and_then(|value| value.as_str())
        .expect("proposal id present");
    assert_eq!(proposal_id, "AC-2026-001");
}

#[test]
fn smart_contract_code_instruction_json_roundtrip() {
    let signing_key =
        KeyPair::try_from_seed(vec![0x33; 32], Algorithm::Ed25519).expect("fixture seed keypair");
    let manifest = ContractManifest {
        seiyaku_name: None,
        code_hash: Some(Hash::prehashed(sample_hash(0xAA))),
        abi_hash: Some(Hash::prehashed(sample_hash(0xBB))),
        compiler_fingerprint: Some("rustc-1.79".to_owned()),
        features_bitmap: Some(42),
        access_set_hints: Some(AccessSetHints {
            read_keys: vec!["account:alice".to_owned()],
            write_keys: vec!["contract:foo".to_owned()],
            dynamic_reads: Vec::new(),
            dynamic_writes: Vec::new(),
        }),
        entrypoints: Some(vec![EntrypointDescriptor {
            name: "kaizen".to_owned(),
            kind: EntryPointKind::Kaizen,
            params: vec![EntrypointParamDescriptor {
                name: "reason".to_owned(),
                type_name: "string".to_owned(),
            }],
            argument_schema: Some(
                iroha_data_model::smart_contract::entrypoint::EntrypointArgumentSchemaV1 {
                    fields: vec![iroha_data_model::smart_contract::entrypoint::EntrypointArgumentFieldV1 {
                        name: "reason".to_owned(),
                        ty: iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                            nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Leaf(
                                iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::String,
                            )],
                        },
                    }],
                },
            ),
            return_type: Some("bool".to_owned()),
            return_schema: Some(
                iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                    nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Leaf(
                        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Bool,
                    )],
                },
            ),
            permission: None,
            read_keys: vec!["contract:ledger".to_owned()],
            write_keys: vec!["contract:ledger".to_owned()],
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        }]),
        states: None,
        kotoba: Some(vec![KotobaTranslationEntry {
            msg_id: "contract.title".to_owned(),
            translations: vec![KotobaTranslation {
                lang: "en".to_owned(),
                text: "Ledger Contract".to_owned(),
            }],
        }]),
        error_codes: None,
        provenance: None,
    }
    .signed(&signing_key);
    let instruction: InstructionBox = Box::new(RegisterSmartContractCode {
        manifest: manifest.clone(),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction)
        .expect("serialize RegisterSmartContractCode instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("RegisterSmartContractCode"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize RegisterSmartContractCode");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn decode_signed_transaction_accepts_supported_norito_rpc_fixture_subset() {
    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/norito_rpc/transaction_fixtures.manifest.json");
    let manifest_bytes = fs::read(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = json::from_slice(&manifest_bytes)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", manifest_path.display()));
    let names = ["typed_fee_payment_gas_limit"];
    let fixtures = manifest
        .get("fixtures")
        .and_then(Value::as_array)
        .expect("norito fixture manifest fixtures array");

    for name in names {
        let matches: Vec<_> = fixtures
            .iter()
            .filter(|fixture| fixture.get("name").and_then(Value::as_str) == Some(name))
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "fixture {name} must occur exactly once in norito fixture manifest"
        );
        let fixture = matches[0];
        let signed_base64 = fixture
            .get("signed_base64")
            .and_then(Value::as_str)
            .expect("fixture signed_base64");
        let signed_bytes = BASE64
            .decode(signed_base64)
            .unwrap_or_else(|err| panic!("failed to decode {name} signed payload: {err}"));
        assert_eq!(
            BASE64.encode(&signed_bytes),
            signed_base64,
            "fixture {name} signed_base64 must be canonical"
        );
        decode_signed_transaction(&signed_bytes)
            .unwrap_or_else(|err| panic!("failed to decode fixture {name}: {err}"));
    }
}

#[test]
fn external_transfer_quantity_parser_enforces_nominal_positive_domain() {
    let quantity = parse_positive_transfer_quantity("1.25").expect("positive quantity must parse");
    assert_eq!(
        quantity,
        Quantity::from_str("1.25").expect("canonical quantity")
    );

    let zero = parse_positive_transfer_quantity("0").expect_err("zero must be rejected");
    assert_eq!(zero.status, napi::Status::InvalidArg);
    assert_eq!(zero.reason, "transfer quantity must be greater than zero");

    for source in ["-1", "1e3", "0.00000000000000000000000000001"] {
        let error = parse_positive_transfer_quantity(source)
            .expect_err("non-quantity input must be rejected");
        assert_eq!(error.status, napi::Status::InvalidArg);
        assert!(
            error.reason.starts_with("invalid transfer quantity:"),
            "unexpected error for {source}: {}",
            error.reason
        );
    }
}

fn authority_fee_payment_json() -> String {
    norito::json::to_json(&FeePaymentIntent::authority(Vec::new(), None))
        .expect("serialize authority fee payment")
}

fn authority_fee_payment_json_with_gas(gas_limit: u64) -> String {
    norito::json::to_json(&FeePaymentIntent::authority(
        Vec::new(),
        NonZeroU64::new(gas_limit),
    ))
    .expect("serialize authority fee payment with gas")
}

#[test]
fn quoted_payload_signer_changes_only_fee_limits_and_rejects_payer_substitution() {
    let keypair =
        KeyPair::try_from_seed(vec![0x6A; 32], Algorithm::Ed25519).expect("authority key");
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("authority address")
        .to_i105_for_discriminant(0x02F1)
        .expect("authority I105");
    let instruction: InstructionBox = Register::<Domain>::domain(Domain::new(
        DomainId::try_new("quote-flow", "universal").expect("domain id"),
    ))
    .into();
    let instruction_json =
        json::to_json(&instruction_to_json_value(&instruction).expect("instruction JSON value"))
            .expect("instruction JSON");
    let draft = build_transaction_payload(
        "quote-flow-chain".to_owned(),
        authority_i105,
        vec![instruction_json],
        authority_fee_payment_json(),
        None,
        Some(1_700_000_000_000),
        Some(60_000),
        Some(7),
    )
    .expect("unsigned transaction draft");
    let mut expected: TransactionPayload =
        json::from_json(&draft.payload_json).expect("decode exact draft JSON");
    let fee_asset = AssetDefinitionId::new(
        DomainId::try_new("fees", "universal").expect("fee domain"),
        "xor".parse().expect("asset name"),
    );
    let quoted_intent = FeePaymentIntent::authority(
        vec![iroha_data_model::transaction::FeeChargeLimit::new(
            iroha_data_model::transaction::FeeChargeKind::Nexus,
            fee_asset,
            "42".parse().expect("fee quantity"),
        )],
        None,
    );
    let quoted_intent_json = json::to_json(&quoted_intent).expect("quote intent JSON");
    let (_, secret) = keypair.private_key().to_bytes();
    let result = sign_quoted_transaction_payload(
        draft.payload_json.clone(),
        quoted_intent_json,
        Uint8Array::from(secret.clone()),
        Some("ed25519".to_owned()),
    )
    .expect("sign quoted payload");
    let signed = decode_signed_transaction(result.signed_transaction.as_ref())
        .expect("decode signed transaction");
    expected.fee_payment = quoted_intent;
    assert_eq!(signed.payload(), &expected);
    signed
        .verify_signature()
        .expect("quoted signature verifies");

    let gas_error = match sign_quoted_transaction_payload(
        draft.payload_json.clone(),
        authority_fee_payment_json_with_gas(1),
        Uint8Array::from(secret.clone()),
        Some("ed25519".to_owned()),
    ) {
        Ok(_) => panic!("quote must not substitute the signed gas bound"),
        Err(error) => error,
    };
    assert!(gas_error.reason.contains("gas bound"));

    let substituted = FeePaymentIntent::sponsor(
        iroha_data_model::nexus::FeeSponsorProgramId::new(
            authority,
            "substituted".parse().expect("program name"),
        ),
        1,
        Vec::new(),
        None,
    );
    let error = match sign_quoted_transaction_payload(
        draft.payload_json,
        json::to_json(&substituted).expect("substituted intent JSON"),
        Uint8Array::from(secret),
        Some("ed25519".to_owned()),
    ) {
        Ok(_) => panic!("quote must not substitute the selected payer"),
        Err(error) => error,
    };
    assert!(error.reason.contains("changed the selected payer"));
}

#[test]
fn external_transfer_payload_builder_and_finalizer_match_native_transaction_model() {
    let authority_key =
        KeyPair::try_from_seed(vec![0x31; 32], Algorithm::Ed25519).expect("authority key");
    let destination_key =
        KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Ed25519).expect("destination key");
    let authority = AccountId::new(authority_key.public_key().clone());
    let destination = AccountId::new(destination_key.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("authority address")
        .to_i105_for_discriminant(0x02F1)
        .expect("authority I105");
    let destination_i105 = AccountAddress::from_account_id(&destination)
        .expect("destination address")
        .to_i105_for_discriminant(0x02F1)
        .expect("destination I105");
    let definition: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("asset definition address");
    let source = AssetId::new(definition, authority.clone()).canonical_literal();

    let built = build_transfer_asset_payload(
        "browser-native-parity".to_owned(),
        authority_i105.clone(),
        source,
        "1.25".to_owned(),
        destination_i105,
        authority_fee_payment_json(),
        Some(r#"{"memo":"native","order":2}"#.to_owned()),
        Some(1_700_000_000_000),
        Some(5_000),
        Some(42),
    )
    .expect("build external transfer payload");
    assert!(!built.payload_bytes.is_empty());
    assert_eq!(built.payload_hash.len(), Hash::LENGTH);

    let builder = TransactionBuilder::decode_payload(built.payload_bytes.as_ref())
        .expect("native payload builder must emit canonical bytes");
    assert_eq!(builder.encode_payload(), built.payload_bytes.as_ref());
    assert_eq!(
        builder.payload_hash_bytes().as_slice(),
        built.payload_hash.as_ref()
    );

    let signature = Signature::try_new(authority_key.private_key(), built.payload_hash.as_ref())
        .expect("external payload signature");
    let (_, public_key_bytes) = authority_key
        .public_key()
        .try_to_bytes()
        .expect("raw Ed25519 public key");
    let finalized = finalize_signed_transaction(JsExternalTransactionSignature {
        payload_bytes: Buffer::from(built.payload_bytes.as_ref().to_vec()),
        payload_hash_hex: Some(hex::encode(built.payload_hash.as_ref())),
        signature: Buffer::from(signature.payload().to_vec()),
        public_key: Buffer::from(public_key_bytes.to_vec()),
        authority: Some(authority_i105),
    })
    .expect("finalize externally signed transaction");

    let transaction = decode_signed_transaction(finalized.signed_transaction.as_ref())
        .expect("finalized versioned transaction must decode");
    transaction
        .verify_signature()
        .expect("finalized transaction signature must verify");
    assert_eq!(transaction.authority(), &authority);
    assert_eq!(
        finalized.signed_transaction.as_ref(),
        <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(
            &transaction
        )
    );
    assert_eq!(finalized.hash.as_ref(), transaction.hash().as_ref());
}

#[test]
fn external_transfer_builder_and_finalizer_reject_adversarial_inputs() {
    let authority_key =
        KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519).expect("authority key");
    let other_key = KeyPair::try_from_seed(vec![0x61; 32], Algorithm::Ed25519).expect("other key");
    let authority = AccountId::new(authority_key.public_key().clone());
    let other = AccountId::new(other_key.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("authority address")
        .to_i105_for_discriminant(0x02F1)
        .expect("authority I105");
    let other_i105 = AccountAddress::from_account_id(&other)
        .expect("other address")
        .to_i105_for_discriminant(0x02F1)
        .expect("other I105");
    let wrong_network_i105 = AccountAddress::from_account_id(&other)
        .expect("other address")
        .to_i105_for_discriminant(42)
        .expect("other-network I105");
    let definition: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("asset definition address");
    let source = AssetId::new(definition.clone(), authority.clone()).canonical_literal();
    let other_source = AssetId::new(definition, other.clone()).canonical_literal();

    assert!(
        build_transfer_asset_payload(
            "browser-native-adversarial".to_owned(),
            authority_i105.clone(),
            source.clone(),
            "1".to_owned(),
            wrong_network_i105,
            authority_fee_payment_json(),
            None,
            Some(1),
            None,
            None,
        )
        .is_err()
    );
    for invalid_quantity in [
        "-1".to_owned(),
        "1.0".to_owned(),
        "+1".to_owned(),
        "01".to_owned(),
        format!("0.{}1", "0".repeat(28)),
    ] {
        assert!(
            build_transfer_asset_payload(
                "browser-native-adversarial".to_owned(),
                authority_i105.clone(),
                source.clone(),
                invalid_quantity.clone(),
                other_i105.clone(),
                authority_fee_payment_json(),
                None,
                Some(1),
                None,
                None,
            )
            .is_err(),
            "external transfer must reject invalid quantity spelling {invalid_quantity:?}",
        );
    }
    assert!(
        build_transfer_asset_payload(
            "browser-native-adversarial".to_owned(),
            authority_i105.clone(),
            other_source,
            "1".to_owned(),
            other_i105.clone(),
            authority_fee_payment_json(),
            None,
            Some(1),
            None,
            None,
        )
        .is_err()
    );
    assert!(
        build_transfer_asset_payload(
            "browser-native-adversarial".to_owned(),
            authority_i105.clone(),
            source.clone(),
            "0".to_owned(),
            other_i105.clone(),
            authority_fee_payment_json(),
            None,
            Some(1),
            None,
            None,
        )
        .is_err()
    );

    let built = build_transfer_asset_payload(
        "browser-native-adversarial".to_owned(),
        authority_i105.clone(),
        source,
        "1".to_owned(),
        other_i105,
        authority_fee_payment_json(),
        None,
        Some(1),
        None,
        None,
    )
    .expect("valid adversarial baseline payload");
    let signature = Signature::try_new(authority_key.private_key(), built.payload_hash.as_ref())
        .expect("baseline signature");
    let (_, public_key_bytes) = authority_key
        .public_key()
        .try_to_bytes()
        .expect("authority public key bytes");
    let (_, other_public_key_bytes) = other_key
        .public_key()
        .try_to_bytes()
        .expect("other public key bytes");
    let valid_input = || JsExternalTransactionSignature {
        payload_bytes: Buffer::from(built.payload_bytes.as_ref().to_vec()),
        payload_hash_hex: Some(hex::encode(built.payload_hash.as_ref())),
        signature: Buffer::from(signature.payload().to_vec()),
        public_key: Buffer::from(public_key_bytes.to_vec()),
        authority: Some(authority_i105.clone()),
    };

    let mut mismatched_hash = valid_input();
    mismatched_hash.payload_hash_hex = Some("00".repeat(Hash::LENGTH));
    assert!(finalize_signed_transaction(mismatched_hash).is_err());

    let mut wrong_public_key = valid_input();
    wrong_public_key.public_key = Buffer::from(other_public_key_bytes.to_vec());
    assert!(finalize_signed_transaction(wrong_public_key).is_err());

    let mut bad_signature = valid_input();
    bad_signature.signature[0] ^= 0x80;
    assert!(finalize_signed_transaction(bad_signature).is_err());

    let mut overlong_payload = valid_input();
    let canonical = overlong_payload.payload_bytes.as_ref();
    assert!(
        canonical[0] < 0x80,
        "fixture begins with a one-byte field length"
    );
    let mut overlong = Vec::with_capacity(canonical.len() + 1);
    overlong.extend_from_slice(&[canonical[0] | 0x80, 0]);
    overlong.extend_from_slice(&canonical[1..]);
    overlong_payload.payload_bytes = Buffer::from(overlong);
    overlong_payload.payload_hash_hex = None;
    assert!(finalize_signed_transaction(overlong_payload).is_err());

    assert!(finalize_signed_transaction(valid_input()).is_ok());
}

#[test]
fn decode_signed_transaction_accepts_versioned_bytes() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let mut builder = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1));
    let signed = builder.sign(keypair.private_key());
    let mut versioned = vec![1];
    versioned.extend(norito::codec::encode_adaptive(&signed));

    let decoded =
        decode_signed_transaction(&versioned).expect("versioned signed transaction must decode");

    assert_eq!(decoded, signed);
}

#[test]
fn sign_js_transaction_checked_signing_verifies() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(asset_definition, authority.clone());
    let instruction: InstructionBox =
        Mint::asset_quantity("10".parse::<Quantity>().expect("valid quantity"), asset_id).into();

    let tx = sign_js_transaction(
        TransactionBuilder::new(
            chain_id,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction]),
        keypair.private_key(),
        "test",
    )
    .expect("checked signing should succeed");

    assert_eq!(tx.authority(), &authority);
    tx.verify_signature()
        .expect("checked signed JS transaction should verify");
}

#[test]
fn sign_transaction_preserves_exact_fee_payment_intent() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let chain_id: ChainId = "fee-intent-preservation".parse().expect("valid chain id");
    let fee_asset = AssetDefinitionId::new(
        DomainId::try_new("fees", "universal").expect("fee domain"),
        "xor".parse().expect("fee asset name"),
    );
    let intent = FeePaymentIntent::authority(
        vec![iroha_data_model::transaction::FeeChargeLimit::new(
            iroha_data_model::transaction::FeeChargeKind::Nexus,
            fee_asset,
            Quantity::from(42_u32),
        )],
        NonZeroU64::new(9_000),
    );
    let mut builder = TransactionBuilder::new(chain_id, authority, intent.clone());
    builder.set_creation_time(Duration::from_millis(1));
    let original = builder.sign(keypair.private_key());
    let (_, secret) = keypair.private_key().to_bytes();

    let resigned = sign_transaction(
        Uint8Array::from(Encode::encode(&original)),
        Uint8Array::from(secret),
    )
    .expect("re-sign transaction");
    let decoded =
        decode_signed_transaction(resigned.as_ref()).expect("decode re-signed transaction");

    assert_eq!(decoded.fee_payment_intent(), &intent);
    decoded
        .verify_signature()
        .expect("re-signed transaction verifies");
}

#[test]
fn smart_contract_bytes_instruction_json_roundtrip() {
    let code_bytes = vec![0xDE, 0xAD, 0xBE, 0xEF];
    let instruction: InstructionBox = Box::new(RegisterSmartContractBytes {
        code_hash: Hash::prehashed(sample_hash(0xCC)),
        code: code_bytes.clone(),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction)
        .expect("serialize RegisterSmartContractBytes instruction");
    let payload = json_value
        .as_object()
        .and_then(|map| map.get("RegisterSmartContractBytes"))
        .and_then(|value| value.as_object())
        .expect("bytes payload present");
    assert_eq!(
        payload.get("code_hash"),
        Some(&json::Value::String(hash_literal(0xCC))),
    );
    assert_eq!(
        payload.get("code"),
        Some(&json::Value::String(STANDARD.encode(&code_bytes))),
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize RegisterSmartContractBytes");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn activate_contract_instance_instruction_json_roundtrip() {
    let authority = AccountId::new(KeyPair::random().public_key().clone());
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &authority,
        1,
        iroha_data_model::nexus::DataSpaceId::new(0),
    )
    .expect("contract address");
    let instruction: InstructionBox = Box::new(ActivateContractInstance {
        contract_address,
        code_hash: Hash::prehashed(sample_hash(0x44)),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction)
        .expect("serialize ActivateContractInstance instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("ActivateContractInstance"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize ActivateContractInstance");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn js_builder_create_kaigi_payload_matches() {
    // Mirrors the payload assembled by the JavaScript builders/tests.
    let host = account_json_literal(&sample_account("wonderland"));
    let billing_account = account_json_literal(&sample_account("wonderland"));
    let relay_id = account_json_literal(&sample_account("wonderland"));
    let payload = norito_json!({
        "Kaigi": norito_json!({
            "CreateKaigi": norito_json!({
                "call": norito_json!({
                    "id": norito_json!({
                        "domain_id": "wonderland.sora",
                        "call_name": "weekly-sync"
                    }),
                    "host": host,
                    "title": "Weekly Sync",
                    "description": "Roadmap alignment",
                    "max_participants": 16,
                    "gas_rate_per_minute": 120,
                    "metadata": norito_json!({
                        "topic": "status"
                    }),
                    "scheduled_start_ms": 1_700_000_000_000_u64,
                    "billing_account": billing_account,
                    "privacy_mode": norito_json!({
                        "mode": "ZkRosterV1",
                        "state": json::Value::Null
                    }),
                    "relay_manifest": norito_json!({
                        "hops": vec![norito_json!({
                            "relay_id": relay_id,
                            "hpke_public_key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=",
                            "weight": 5
                        })],
                        "expiry_ms": 1_700_111_000_000_u64
                    })
                })
            })
        })
    });
    let json_payload = json::to_json(&payload).expect("serialize payload to json");

    let value: json::Value =
        norito::json::from_json(&json_payload).expect("parse builder json into Value");
    if let Some(host) = value
        .get("Kaigi")
        .and_then(|v| v.get("CreateKaigi"))
        .and_then(|v| v.get("call"))
        .and_then(|v| v.get("host"))
        .and_then(|v| v.as_str())
    {
        AccountId::parse_encoded(host)
            .map(iroha_data_model::account::ParsedAccountId::into_account_id)
            .expect("host account id");
    }
    if let Some(billing) = value
        .get("Kaigi")
        .and_then(|v| v.get("CreateKaigi"))
        .and_then(|v| v.get("call"))
        .and_then(|v| v.get("billing_account"))
        .and_then(|v| v.as_str())
    {
        AccountId::parse_encoded(billing)
            .map(iroha_data_model::account::ParsedAccountId::into_account_id)
            .expect("billing account id");
    }
    if let Some(relay_id) = value
        .get("Kaigi")
        .and_then(|v| v.get("CreateKaigi"))
        .and_then(|v| v.get("call"))
        .and_then(|v| v.get("relay_manifest"))
        .and_then(|v| v.get("hops"))
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("relay_id"))
        .and_then(|v| v.as_str())
    {
        AccountId::parse_encoded(relay_id)
            .map(iroha_data_model::account::ParsedAccountId::into_account_id)
            .expect("relay account id");
    }

    instruction_from_json(&json_payload).expect("JS builder payload must be parsable");
}

#[test]
fn decode_signed_contract_call_json_exposes_expected_code_hash() {
    disable_packed_struct_once();
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let expected_code_hash = Hash::new(b"js-decoder-contract-code");
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &authority,
        3,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let transaction = TransactionBuilder::new(
        ChainId::from("js-contract-call"),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::ContractCall(
        iroha_data_model::transaction::executable::ContractInvocation {
            contract_address,
            expected_code_hash,
            entrypoint: "run".to_owned(),
            arguments: None,
        },
    ))
    .sign(keypair.private_key());
    let bytes = norito::to_bytes(&transaction).expect("encode signed transaction");
    let decoded = decode_signed_transaction_json(Uint8Array::from(bytes))
        .expect("decode signed transaction JSON");
    let value: json::Value = json::from_str(&decoded).expect("parse decoder JSON");
    let expected_code_hash_literal =
        json::to_value(&expected_code_hash).expect("serialize expected code hash");

    assert_eq!(
        value
            .get("payload")
            .and_then(|payload| payload.get("instructions"))
            .and_then(|instructions| instructions.get("ContractCall"))
            .and_then(|call| call.get("expected_code_hash"))
            .and_then(json::Value::as_str),
        expected_code_hash_literal.as_str()
    );
}

#[test]
fn build_transaction_from_instructions_json_roundtrip() {
    disable_packed_struct_once();
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let authority = AccountId::new(keypair.public_key().clone());

    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(asset_definition, authority.clone());

    let instruction_box: InstructionBox = Mint::asset_quantity(
        Quantity::from_str("10").expect("valid quantity"),
        asset_id.clone(),
    )
    .into();

    let instruction_json = json::to_json(&instruction_to_json_value(&instruction_box).unwrap())
        .expect("instruction json");

    let (_, secret_bytes) = keypair.private_key().to_bytes();

    let result = build_transaction_from_instructions_json(
        chain_id.clone(),
        authority.clone(),
        vec![instruction_json],
        authority_fee_payment_json(),
        None,
        Some(1_700_000_000_000),
        Some(5_000),
        Some(42),
        &secret_bytes,
        None,
    )
    .expect("transaction built");

    let tx = decode_signed_transaction(result.signed_transaction.as_ref()).expect("decode");
    assert_eq!(tx.authority(), &authority);
    assert_eq!(tx.chain(), &chain_id);
    tx.verify_signature()
        .expect("assembled transaction signature should verify");
    match tx.instructions() {
        Executable::Instructions(batch) => {
            assert_eq!(batch.len(), 1);
            assert_eq!(batch.iter().next().unwrap(), &instruction_box);
        }
        other => panic!("expected instruction batch, got {other:?}"),
    }
    assert_eq!(
        result.hash.as_ref(),
        tx.hash().as_ref(),
        "hash must match signed transaction hash"
    );
}

#[test]
fn build_executable_batch_transaction_preserves_mixed_order_and_tag() {
    disable_packed_struct_once();
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let contract_address = ContractAddress::derive(0, &authority, 9, DataSpaceId::UNIVERSAL)
        .expect("contract address");
    let expected_code_hash = Hash::new(b"js-host-mixed-batch-code");
    let instruction: InstructionBox = Register::<Domain>::domain(Domain::new(
        DomainId::try_new("mixed-batch", "universal").expect("domain id"),
    ))
    .into();
    let instruction_value =
        instruction_to_json_value(&instruction).expect("instruction JSON value");
    let instruction_entry = json::to_json(&norito_json!({
        "kind": "instruction",
        "instruction": instruction_value
    }))
    .expect("instruction entry JSON");
    let call_entry = json::to_json(&norito_json!({
        "kind": "contractCall",
        "contractAddress": contract_address.to_string(),
        "expectedCodeHash": hex::encode_upper(expected_code_hash.as_ref()),
        "entrypoint": "run",
        "arguments": vec![0x4b_u8, 0x4f, 0x54, 0x4f]
    }))
    .expect("contract-call entry JSON");
    let (_, secret) = keypair.private_key().to_bytes();

    let result = build_executable_batch_transaction(
        "mixed-batch-chain".to_owned(),
        account_json_literal(&authority),
        vec![instruction_entry.clone(), call_entry, instruction_entry],
        authority_fee_payment_json_with_gas(10_000),
        None,
        Some(1_700_000_000_000),
        Some(5_000),
        Some(42),
        Uint8Array::from(secret),
        Some("ed25519".to_owned()),
    )
    .expect("mixed batch transaction");

    let tx = decode_signed_transaction(result.signed_transaction.as_ref()).expect("decode");
    assert_eq!(&tx.instructions().encode()[..4], &4_u32.to_le_bytes());
    let Executable::Batch(entries) = tx.instructions() else {
        panic!("expected batch executable")
    };
    assert_eq!(entries.len(), 3);
    assert!(matches!(entries[0], ExecutableBatchItem::Instruction(_)));
    let ExecutableBatchItem::ContractCall(invocation) = &entries[1] else {
        panic!("expected contract call in the middle")
    };
    assert_eq!(invocation.contract_address, contract_address);
    assert_eq!(invocation.expected_code_hash, expected_code_hash);
    assert_eq!(invocation.entrypoint, "run");
    assert_eq!(
        invocation.arguments.as_deref(),
        Some(&[0x4b, 0x4f, 0x54, 0x4f][..])
    );
    assert!(matches!(entries[2], ExecutableBatchItem::Instruction(_)));
}

#[test]
fn executable_batch_parser_requires_gas_for_contract_calls() {
    let fee_payment = FeePaymentIntent::authority(Vec::new(), None);
    let error = checked_batch_executable(
        vec![ExecutableBatchItem::ContractCall(ContractInvocation {
            contract_address: "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
                .parse()
                .expect("contract address"),
            expected_code_hash: Hash::new(b"js-host-missing-gas"),
            entrypoint: "run".to_owned(),
            arguments: None,
        })],
        &fee_payment,
    )
    .expect_err("contract call requires gas");
    assert!(error.reason.contains("gas limit is required"));
}

#[test]
fn build_ivm_proved_transaction_roundtrip() {
    disable_packed_struct_once();
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let authority = AccountId::new(keypair.public_key().clone());
    let proved = IvmProved {
        bytecode: IvmBytecode::from_compiled(vec![0x4e, 0x52, 0x54, 0x30]),
        overlay: Vec::<InstructionBox>::new().into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas-policy"),
    };
    let attachment = ProofAttachment::new_ref(
        "halo2/ipa".parse().expect("backend ident"),
        ProofBox::new(
            "halo2/ipa".parse().expect("proof backend ident"),
            vec![0xAA, 0xBB, 0xCC],
        ),
        VerifyingKeyId::new("halo2/ipa", "ivm-exec-v1"),
    );
    let proved_json = json::to_json(&proved).expect("proved json");
    let attachment_json = json::to_json(&attachment).expect("attachment json");
    let (_, secret_bytes) = keypair.private_key().to_bytes();

    let draft = build_ivm_proved_transaction_payload(
        chain_id.to_string(),
        account_json_literal(&authority),
        proved_json.clone(),
        attachment_json.clone(),
        authority_fee_payment_json_with_gas(1_000),
        None,
        Some(1_700_000_000_000),
        Some(5_000),
        Some(42),
    )
    .expect("unsigned transaction built");
    let draft_payload: TransactionPayload =
        json::from_json(&draft.payload_json).expect("decode unsigned payload");
    assert_eq!(draft.payload_bytes.as_ref(), draft_payload.encode());
    assert_eq!(
        draft.payload_hash.as_ref(),
        TransactionBuilder::from_payload(draft_payload.clone())
            .expect("valid payload")
            .payload_hash_bytes()
    );
    assert_eq!(
        draft_payload.instructions,
        Executable::IvmProved(proved.clone())
    );

    let quoted = FeePaymentIntent::authority(
        vec![iroha_data_model::transaction::FeeChargeLimit::new(
            iroha_data_model::transaction::FeeChargeKind::PipelineGas,
            AssetDefinitionId::new(
                DomainId::try_new("fees", "universal").expect("fee domain"),
                "xor".parse().expect("asset name"),
            ),
            "5".parse().expect("fee amount"),
        )],
        NonZeroU64::new(1_000),
    );
    let quoted_result = sign_quoted_ivm_proved_transaction_payload(
        draft.payload_json,
        attachment_json.clone(),
        json::to_json(&quoted).expect("quote json"),
        Uint8Array::from(secret_bytes.clone()),
        None,
    )
    .expect("quoted transaction signed");
    let quoted_tx =
        decode_signed_transaction(quoted_result.signed_transaction.as_ref()).expect("decode");
    assert_eq!(quoted_tx.fee_payment_intent(), &quoted);
    assert_eq!(
        quoted_tx.attachments(),
        Some(
            &ProofAttachmentList::try_from(vec![attachment.clone()])
                .expect("one attachment is a valid bounded proof list"),
        )
    );
    quoted_tx
        .verify_signature()
        .expect("quoted transaction signature verifies");

    let result = build_ivm_proved_transaction(
        chain_id.to_string(),
        account_json_literal(&authority),
        proved_json,
        attachment_json,
        authority_fee_payment_json_with_gas(1_000),
        None,
        Some(1_700_000_000_000),
        Some(5_000),
        Some(42),
        Uint8Array::from(secret_bytes.to_vec()),
        None,
    )
    .expect("transaction built");

    let tx = decode_signed_transaction(result.signed_transaction.as_ref()).expect("decode");
    assert_eq!(tx.authority(), &authority);
    assert_eq!(tx.chain(), &chain_id);
    match tx.instructions() {
        Executable::IvmProved(decoded) => {
            assert_eq!(decoded, &proved);
        }
        other => panic!("expected IvmProved executable, got {other:?}"),
    }
    let attachments = tx.attachments().expect("proof attachments");
    assert_eq!(attachments.as_slice(), [attachment]);
    assert_eq!(
        result.hash.as_ref(),
        tx.hash().as_ref(),
        "hash must match signed transaction hash"
    );
}

#[test]
fn parse_account_id_accepts_taira_i105_literals() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(369)
        .expect("taira i105");

    let parsed = parse_account_id(&authority_i105, "authority account id")
        .expect("parse Taira I105 account id");

    assert_eq!(parsed, authority);
}

#[test]
fn i105_discriminant_hint_decodes_valid_literals_only() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(42)
        .expect("custom i105");

    assert_eq!(i105_discriminant_hint(&authority_i105), Some(42));
    assert_eq!(
        i105_discriminant_hint(&authority_i105.replacen("n42", "n00042", 1)),
        None
    );

    let mut chars = authority_i105.chars().collect::<Vec<_>>();
    let last = chars.len().saturating_sub(1);
    chars[last] = if chars[last] == '1' { '2' } else { '1' };
    let tampered = chars.into_iter().collect::<String>();
    assert_eq!(i105_discriminant_hint(&tampered), None);
    assert_eq!(i105_discriminant_hint("n"), None);
    assert_eq!(i105_discriminant_hint("nabc"), None);
    assert_eq!(i105_discriminant_hint("n65536payload"), None);
}

#[test]
fn account_address_parse_encoded_reports_embedded_numeric_prefix() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(42)
        .expect("custom i105");

    let inferred = account_address_parse_encoded(authority_i105.clone(), None)
        .expect("parse custom I105 address");
    assert_eq!(inferred.network_prefix, Some(42));

    let explicit =
        account_address_parse_encoded(authority_i105, Some(42)).expect("parse explicit I105");
    assert_eq!(explicit.network_prefix, Some(42));
}

#[test]
fn parse_account_id_accepts_numeric_custom_i105_literals() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(42)
        .expect("custom i105");
    assert!(
        authority_i105.starts_with("n42"),
        "custom I105 account must use the numeric sentinel"
    );

    let parsed = parse_account_id(&authority_i105, "authority account id")
        .expect("parse custom I105 account id");

    assert_eq!(parsed, authority);
}

#[test]
fn parse_account_id_rejects_noncanonical_and_tampered_numeric_custom_i105_literals() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(42)
        .expect("custom i105");

    let noncanonical = authority_i105.replacen("n42", "n00042", 1);
    assert!(
        parse_account_id(&noncanonical, "authority account id").is_err(),
        "noncanonical numeric sentinel must be rejected"
    );

    let mut chars = authority_i105.chars().collect::<Vec<_>>();
    let last = chars.len().saturating_sub(1);
    chars[last] = if chars[last] == '1' { '2' } else { '1' };
    let tampered = chars.into_iter().collect::<String>();
    assert!(
        parse_account_id(&tampered, "authority account id").is_err(),
        "payload/checksum tampering must be rejected"
    );
}

#[test]
fn build_transaction_accepts_taira_i105_shield_fields() {
    disable_packed_struct_once();
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let authority_i105 = AccountAddress::from_account_id(&authority)
        .expect("account address")
        .to_i105_for_discriminant(369)
        .expect("taira i105");
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain"),
        "rose".parse().expect("name"),
    );
    let instruction = Shield::new(
        asset_definition,
        authority.clone(),
        7_u128,
        [0x11; 32],
        iroha_data_model::confidential::ConfidentialEncryptedPayload::new(
            [0x22; 32],
            [0x33; 24],
            b"ciphertext".to_vec(),
        ),
    );
    let instruction_box: InstructionBox = instruction.into();
    let mut instruction_json =
        instruction_to_json_value(&instruction_box).expect("instruction json");
    instruction_json
        .get_mut("zk")
        .and_then(json::Value::as_object_mut)
        .and_then(|zk| zk.get_mut("Shield"))
        .and_then(json::Value::as_object_mut)
        .expect("shield payload")
        .insert(
            "from".to_owned(),
            json::Value::String(authority_i105.clone()),
        );
    let instruction_json = json::to_json(&instruction_json).expect("serialized instruction json");
    let (_, secret_bytes) = keypair.private_key().to_bytes();

    let result = build_transaction(
        chain_id.to_string(),
        authority_i105,
        vec![instruction_json],
        authority_fee_payment_json(),
        None,
        None,
        None,
        None,
        Uint8Array::from(secret_bytes.to_vec()),
        None,
    )
    .expect("transaction built");

    let tx = decode_signed_transaction(result.signed_transaction.as_ref()).expect("decode");
    assert_eq!(tx.authority(), &authority);
    match tx.instructions() {
        Executable::Instructions(batch) => {
            assert_eq!(batch.len(), 1);
            let first = batch.iter().next().expect("shield instruction");
            let shield = first
                .as_any()
                .downcast_ref::<Shield>()
                .expect("shield instruction");
            assert_eq!(shield.from, authority);
        }
        other => panic!("expected instruction batch, got {other:?}"),
    }
}

#[test]
fn decode_transaction_receipt_json_roundtrip() {
    let key_pair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let payload = TransactionSubmissionReceiptPayload {
        tx_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0xA5; 32])),
        entrypoint_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0xA5; 32])),
        signed_transaction_hash: None,
        submitted_at_ms: 42,
        submitted_at_height: 7,
        signer: key_pair.public_key().clone(),
    };
    let receipt = TransactionSubmissionReceipt::sign(payload, &key_pair);
    let bytes = to_bytes(&receipt).expect("encode receipt");
    let decoded = decode_transaction_receipt_json(bytes.into()).expect("decode receipt into json");
    let expected = json::to_json(&receipt).expect("serialize receipt json");
    assert_eq!(decoded, expected);
}

#[test]
fn build_transaction_with_empty_instructions_fails() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let (_, secret_bytes) = keypair.private_key().to_bytes();

    let result = build_transaction_from_instructions_json(
        chain_id,
        authority,
        Vec::new(),
        authority_fee_payment_json(),
        None,
        None,
        None,
        None,
        &secret_bytes,
        None,
    );

    assert!(result.is_err());
}

#[test]
fn instruction_batch_hash_binds_every_authorized_instruction() {
    let first = hash_instruction_batch(vec![
        "{\"Mint\":{\"TriggerRepetitions\":{\"object\":1,\"destination\":\"demo::trigger\"}}}"
            .to_owned(),
    ])
    .expect("hash first instruction batch");
    let second = hash_instruction_batch(vec![
        "{\"Mint\":{\"TriggerRepetitions\":{\"object\":2,\"destination\":\"demo::trigger\"}}}"
            .to_owned(),
    ])
    .expect("hash second instruction batch");

    assert_eq!(first.len(), 32);
    assert_eq!(second.len(), 32);
    assert_ne!(first.as_ref(), second.as_ref());
}

#[test]
fn cancel_asset_lock_json_uses_exact_compare_and_cancel_shape() {
    let cancel = CancelAssetLock::new(
        EscrowId::new(Hash::new(b"js-host-cancel-asset-lock")),
        Quantity::from(15_u32),
    );
    let input = norito_json!({
        "CancelAssetLock": json::to_value(&cancel).expect("cancel JSON")
    });
    let instruction = value_to_instruction(input.clone()).expect("parse CancelAssetLock");
    assert_eq!(
        instruction
            .as_any()
            .downcast_ref::<CancelAssetLock>()
            .expect("typed CancelAssetLock"),
        &cancel
    );
    assert_eq!(
        instruction_to_json_value(&instruction).expect("render CancelAssetLock"),
        input
    );

    let bytes = norito::to_bytes(&InstructionBox::from(cancel))
        .expect("encode CancelAssetLock instruction");
    let decoded = decode_instruction_aligned(&bytes).expect("decode CancelAssetLock instruction");
    assert!(
        decoded.as_any().downcast_ref::<CancelAssetLock>().is_some(),
        "native decoder must preserve the typed CancelAssetLock"
    );
}

#[test]
fn cancel_asset_lock_json_rejects_legacy_zero_and_noncanonical_inputs() {
    let cancel = CancelAssetLock::new(
        EscrowId::new(Hash::new(b"js-host-cancel-asset-lock-strict")),
        Quantity::from(15_u32),
    );
    let canonical_payload = json::to_value(&cancel).expect("cancel JSON");

    for missing in ["escrow_id", "expected_remaining_amount"] {
        let mut payload = canonical_payload.clone();
        payload
            .as_object_mut()
            .expect("cancel payload object")
            .remove(missing);
        let error = value_to_instruction(norito_json!({
            "CancelAssetLock": payload
        }))
        .expect_err("missing CancelAssetLock field must be rejected");
        assert!(
            error.reason.contains("missing field"),
            "unexpected missing-{missing} error: {}",
            error.reason
        );
    }

    for amount in [
        json::Value::String("0".to_owned()),
        json::Value::String("-1".to_owned()),
        json::Value::String("01".to_owned()),
        json::Value::String("1.0".to_owned()),
        json::Value::Number(json::Number::from(1_u64)),
    ] {
        let mut payload = canonical_payload.clone();
        payload
            .as_object_mut()
            .expect("cancel payload object")
            .insert("expected_remaining_amount".to_owned(), amount);
        value_to_instruction(norito_json!({
            "CancelAssetLock": payload
        }))
        .expect_err("invalid CancelAssetLock quantity must be rejected");
    }

    let mut payload = canonical_payload.clone();
    payload
        .as_object_mut()
        .expect("cancel payload object")
        .insert("compatibility".to_owned(), json::Value::Bool(true));
    let error = value_to_instruction(norito_json!({
        "CancelAssetLock": payload
    }))
    .expect_err("CancelAssetLock must reject compatibility fields");
    assert!(error.reason.contains("unexpected field"));

    let canonical_escrow = canonical_payload
        .as_object()
        .and_then(|payload| payload.get("escrow_id"))
        .and_then(json::Value::as_str)
        .expect("canonical CancelAssetLock escrow id")
        .to_owned();
    let bare_escrow = canonical_escrow
        .strip_prefix("hash:")
        .and_then(|literal| literal.split_once('#'))
        .map(|(body, _)| body.to_owned())
        .expect("canonical hash literal");
    for escrow_id in [bare_escrow, canonical_escrow.to_lowercase()] {
        let mut payload = canonical_payload.clone();
        payload
            .as_object_mut()
            .expect("cancel payload object")
            .insert("escrow_id".to_owned(), json::Value::String(escrow_id));
        let error = value_to_instruction(norito_json!({
            "CancelAssetLock": payload
        }))
        .expect_err("noncanonical CancelAssetLock escrow id must be rejected");
        assert!(
            error
                .reason
                .contains("canonical uppercase checksummed hash literal"),
            "unexpected noncanonical escrow-id error: {}",
            error.reason
        );
    }

    let error = value_to_instruction(norito_json!({
        "CancelAssetLock": canonical_payload,
        "compatibility": true
    }))
    .expect_err("CancelAssetLock envelope must contain one instruction");
    assert!(error.reason.contains("envelope contains unexpected field"));

    let zero: InstructionBox = CancelAssetLock::new(
        EscrowId::new(Hash::new(b"js-host-zero-cancel-asset-lock")),
        Quantity::from(0_u32),
    )
    .into();
    let error = instruction_to_json_value(&zero)
        .expect_err("native renderer must reject a zero precondition");
    assert!(error.reason.contains("must be positive"));
}

#[test]
fn settlement_instruction_json_is_explicit_and_canonical() {
    let settle = SettleFxCorridor {
        policy_id: "aed_pkr".parse().expect("policy name"),
        expected_policy_revision: 3,
        source_asset_definition_id: AssetDefinitionId::new(
            DomainId::try_new("cbuae", "universal").expect("source asset domain"),
            "aed".parse().expect("source asset name"),
        ),
        destination_asset_definition_id: AssetDefinitionId::new(
            DomainId::try_new("sbp", "universal").expect("destination asset domain"),
            "pkr".parse().expect("destination asset name"),
        ),
        settlement_id: "fx_1".parse().expect("settlement id"),
        recipient: AccountId::new(
            KeyPair::random_with_algorithm(Algorithm::Ed25519)
                .public_key()
                .clone(),
        ),
        source_amount: Quantity::from(5_u32),
    };
    let input = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": json::to_value(&settle).expect("settle JSON")
        })
    });
    let instruction = value_to_instruction(input.clone()).expect("parse settlement");
    assert!(
        instruction
            .as_any()
            .downcast_ref::<SettlementInstructionBox>()
            .is_some()
    );
    assert_eq!(
        instruction_to_json_value(&instruction).expect("render settlement"),
        input
    );

    let multiple = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": json::to_value(&settle).expect("settle JSON"),
            "Dvp": Value::Object(Map::new())
        })
    });
    assert!(value_to_instruction(multiple).is_err());

    let mut invalid = json::to_value(&settle).expect("settle JSON");
    invalid
        .as_object_mut()
        .expect("settlement payload object")
        .insert("source_amount".into(), Value::String("-1".into()));
    let negative = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": invalid
        })
    });
    assert!(value_to_instruction(negative).is_err());

    let mut unknown_payload = json::to_value(&settle).expect("settle JSON");
    unknown_payload
        .as_object_mut()
        .expect("settlement payload object")
        .insert("compatibility".to_owned(), Value::Bool(true));
    let unknown_field = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": unknown_payload
        })
    });
    let error = value_to_instruction(unknown_field)
        .expect_err("SettleFxCorridor must reject unknown fields");
    assert!(error.reason.contains("unexpected field"));

    let mut missing_payload = json::to_value(&settle).expect("settle JSON");
    missing_payload
        .as_object_mut()
        .expect("settlement payload object")
        .remove("expected_policy_revision");
    let missing_field = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": missing_payload
        })
    });
    let error = value_to_instruction(missing_field)
        .expect_err("SettleFxCorridor must reject missing fields");
    assert!(error.reason.contains("missing field"));

    let extra_envelope = norito_json!({
        "Settlement": norito_json!({
            "SettleFxCorridor": json::to_value(&settle).expect("settle JSON")
        }),
        "compatibility": true
    });
    let error = value_to_instruction(extra_envelope)
        .expect_err("Settlement must use the explicit envelope parser");
    assert!(error.reason.contains("envelope contains unexpected field"));
}

#[test]
fn embedded_source_revision_reports_the_build_marker() {
    assert_eq!(
        embedded_source_revision(),
        option_env!("IROHA_GIT_COMMIT_HASH").unwrap_or("unknown")
    );
}

#[test]
fn register_account_json_uses_the_explicit_strict_envelope_parser() {
    let account = NewAccount::new(AccountId::new(
        KeyPair::random_with_algorithm(Algorithm::Ed25519)
            .public_key()
            .clone(),
    ));
    let account_json = json::to_value(&account).expect("serialize new account");
    let canonical = norito_json!({
        "Register": norito_json!({
            "Account": account_json.clone()
        })
    });
    value_to_instruction(canonical).expect("parse canonical account registration");

    let account_id = account_json
        .get("id")
        .cloned()
        .expect("serialized account id");
    let defaults = norito_json!({
        "Register": norito_json!({
            "Account": norito_json!({
                "id": account_id
            })
        })
    });
    value_to_instruction(defaults).expect("current optional account defaults");

    let mut unknown_account_json = account_json.clone();
    unknown_account_json
        .as_object_mut()
        .expect("account JSON object")
        .insert("compatibility".to_owned(), json::Value::Bool(true));
    let unknown_field = norito_json!({
        "Register": norito_json!({
            "Account": unknown_account_json
        })
    });
    assert!(value_to_instruction(unknown_field).is_err());

    let extra_variant = norito_json!({
        "Register": norito_json!({
            "Account": account_json.clone(),
            "Compatibility": norito::json::Value::Object(norito::json::Map::new())
        })
    });
    assert!(value_to_instruction(extra_variant).is_err());

    let extra_envelope = norito_json!({
        "Register": norito_json!({
            "Account": account_json
        }),
        "SetParameter": norito::json::Value::Object(norito::json::Map::new())
    });
    let error = value_to_instruction(extra_envelope)
        .expect_err("Register envelope must reject sibling instructions");
    assert!(error.reason.contains("envelope contains unexpected field"));
    assert!(value_to_instruction(norito_json!({"Register": json::Value::Null})).is_err());
}

#[test]
fn build_time_trigger_action_encodes_expected_schedule() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority_id = AccountId::new(keypair.public_key().clone());
    let encoded = build_time_trigger_action(
        account_json_literal(&authority_id),
        vec![
            "{\"Mint\":{\"TriggerRepetitions\":{\"object\":1,\"destination\":\"demo::trigger\"}}}"
                .to_owned(),
        ],
        1_735_000_000_000i64,
        Some(60_000i64),
        Some(2),
        Some("{\"label\":\"demo\"}".to_owned()),
    )
    .expect("time trigger action");
    let bytes = STANDARD.decode(encoded).expect("base64");
    let archived = from_bytes::<Action>(&bytes).expect("decode action");
    let action = Action::try_deserialize(archived).expect("action value");
    assert_eq!(action.authority(), &authority_id);
    assert!(matches!(action.repeats(), Repeats::Exactly(2)));
    match action.filter() {
        EventFilterBox::Time(TimeEventFilter(ExecutionTime::Schedule(schedule))) => {
            assert_eq!(schedule.start_ms, 1_735_000_000_000);
            assert_eq!(schedule.period_ms, Some(60_000));
        }
        other => panic!("unexpected filter: {other:?}"),
    }
    assert!(
        action
            .metadata()
            .contains(&"label".parse().expect("label key"))
    );
}

#[test]
fn build_precommit_trigger_action_encodes_filter() {
    let keypair = KeyPair::random_with_algorithm(Algorithm::Ed25519);
    let authority_id = AccountId::new(keypair.public_key().clone());
    let encoded = build_precommit_trigger_action(
        account_json_literal(&authority_id),
        vec![
            "{\"Mint\":{\"TriggerRepetitions\":{\"object\":1,\"destination\":\"demo::trigger\"}}}"
                .to_owned(),
        ],
        None,
        None,
    )
    .expect("pre-commit action");
    let bytes = STANDARD.decode(encoded).expect("base64");
    let archived = from_bytes::<Action>(&bytes).expect("decode action");
    let action = Action::try_deserialize(archived).expect("action value");
    assert_eq!(action.authority(), &authority_id);
    assert!(matches!(action.repeats(), Repeats::Indefinitely));
    match action.filter() {
        EventFilterBox::Time(TimeEventFilter(ExecutionTime::PreCommit)) => {}
        other => panic!("unexpected filter: {other:?}"),
    }
}

#[test]
fn da_manifest_chunker_handle_binding_resolves_profile() {
    ensure_packed_struct_disabled();
    let fixture = build_da_manifest_fixture();
    let handle = da_manifest_chunker_handle(Buffer::from(fixture.manifest_bytes.clone()).into())
        .expect("chunker handle");
    assert_eq!(handle, "sorafs.sf1@1.0.0");
}

#[test]
fn local_fetch_integrity_error_maps_to_invalid_argument() {
    let error = map_local_fetch_error(LocalFetchError::IntegrityVerificationDisabled(
        "verify_digests",
    ));

    assert_eq!(error.status, napi::Status::InvalidArg);
    assert_eq!(
        error.reason,
        "verify_digests must remain enabled for first-release SoraFS fetch integrity"
    );
}

#[test]
fn da_proof_summary_binding_verifies_payload() {
    ensure_packed_struct_disabled();
    let fixture = build_da_manifest_fixture();
    let summary = da_generate_proof_summary(
        Buffer::from(fixture.manifest_bytes.clone()),
        Buffer::from(fixture.payload.clone()),
        Some(JsDaProofOptions {
            sample_count: Some(3),
            sample_seed: Some(JsU64(99)),
            leaf_indexes: Some(vec![0, 1]),
        }),
    )
    .expect("proof summary");
    assert_eq!(summary.blob_hash_hex, hex::encode(fixture.blob_hash));
    assert_eq!(summary.chunk_root_hex, hex::encode(fixture.chunk_root));
    assert_eq!(summary.leaf_count.0, fixture.leaf_count as u64);
    assert_eq!(summary.sample_count, 3);
    assert!(!summary.proofs.is_empty());
    assert!(summary.proofs.iter().all(|proof| proof.verified));
}

#[test]
fn taikai_cache_stats_conversion_populates_js_struct() {
    let mut evictions = EvictionStats::default();
    evictions.hot.expired = 1;
    evictions.hot.capacity = 2;
    evictions.warm.expired = 3;
    evictions.warm.capacity = 4;
    evictions.cold.expired = 5;
    evictions.cold.capacity = 6;

    let stats = TaikaiCacheStatsSnapshot {
        hits: TierStats {
            hot: 7,
            warm: 8,
            cold: 9,
        },
        misses: 10,
        inserts: TierStats {
            hot: 11,
            warm: 12,
            cold: 13,
        },
        evictions,
        promotions: PromotionStats {
            warm_to_hot: 14,
            cold_to_warm: 15,
            cold_to_hot: 16,
        },
        qos_denials: QosStats {
            priority: 17,
            standard: 18,
            bulk: 19,
        },
    };

    let js = JsTaikaiCacheStats::from(stats);
    assert_eq!(js.hits.hot.0, 7);
    assert_eq!(js.evictions.warm.capacity.0, 4);
    assert_eq!(js.promotions.cold_to_hot.0, 16);
    assert_eq!(js.qos_denials.standard.0, 18);
    assert_eq!(js.misses.0, 10);
}

#[test]
fn taikai_queue_stats_conversion_populates_js_struct() {
    let queue = TaikaiPullQueueStats {
        pending_segments: 2,
        pending_bytes: 3,
        pending_batches: 4,
        in_flight_batches: 5,
        hedged_batches: 6,
        shaper_denials: QosStats {
            priority: 1,
            standard: 2,
            bulk: 3,
        },
        dropped_segments: 7,
        failovers: 8,
        open_circuits: 9,
    };

    let js = JsTaikaiQueueStats::from(queue);
    assert_eq!(js.pending_segments.0, 2);
    assert_eq!(js.shaper_denials.bulk.0, 3);
    assert_eq!(js.hedged_batches.0, 6);
    assert_eq!(js.open_circuits.0, 9);
}
