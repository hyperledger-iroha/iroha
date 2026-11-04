// Native account inspection archive tests, included in the parent test module.

fn captured_fields(mut bytes: &[u8], flags: u8) -> Vec<&[u8]> {
    let mut fields = Vec::new();
    while !bytes.is_empty() {
        let (length, prefix) = norito::core::read_len_from_slice_with_flags(bytes, flags).unwrap();
        let end = prefix.checked_add(length).unwrap();
        fields.push(bytes.get(prefix..end).unwrap());
        bytes = &bytes[end..];
        assert!(fields.len() <= 128, "bounded captured tuple");
    }
    fields
}

fn inspected_archive_matches(network: &NetworkId, literal: &str, original_field: &[u8]) {
    let response = inspect(network, &body(network, literal)).unwrap();
    let frame = BASE64_STANDARD
        .decode(&response.account_id_norito_base64)
        .unwrap();
    assert!(frame.len() <= MAX_ACCOUNT_FRAME_BYTES);
    assert_eq!(
        BASE64_STANDARD.encode(&frame),
        response.account_id_norito_base64
    );
    let header = norito::core::Header::read(frame.as_slice()).unwrap();
    assert_eq!(
        header.schema,
        norito::schema::identity::frame_hash::<AccountId>()
    );
    assert_eq!(header.major, norito::core::VERSION_MAJOR);
    assert_eq!(header.minor, norito::core::VERSION_MINOR);
    assert_eq!(header.flags, norito::core::default_encode_flags());
    let decoded = norito::decode_from_bytes::<AccountId>(&frame).unwrap();
    assert_eq!(decoded.to_string(), literal);
    assert_eq!(frame, norito::encode_canonical(&decoded).unwrap());
    let view = norito::core::from_bytes_view(&frame).unwrap();
    assert_eq!(
        view.as_bytes(),
        original_field,
        "exact retained payload field, not a rebuilt transaction"
    );
    // The HTTP header encoding is not the Norito AccountId archive.
    assert_ne!(
        hex::decode(response.canonical_hex.strip_prefix("0x").unwrap()).unwrap(),
        original_field
    );
    let json = norito::json::to_vec(&response).unwrap();
    assert!(json.len() <= MAX_RESPONSE_BYTES);
}

fn check_captured_transaction(network: &NetworkId, payload: &[u8], expected_payer: &str) {
    use iroha_data_model::{
        isi::institutional_fee::{ApproveInstitutionalPaymentV1, ProposeInstitutionalPaymentV1},
        transaction::{Executable, TransactionBuilder},
    };
    // The genuine native decoder first establishes the exact full payload; the
    // following borrowed slices identify fields of that retained original only.
    let builder = TransactionBuilder::decode_payload(payload).unwrap();
    assert_eq!(builder.encode_payload(), payload);
    let transaction = builder.payload();
    assert!(
        transaction
            .authority
            .controller()
            .single_signatory()
            .is_some()
    );
    let flags = norito::core::default_encode_flags();
    let fields = captured_fields(payload, flags);
    assert_eq!(fields.len(), 9);
    inspected_archive_matches(network, &transaction.authority.to_string(), fields[1]);
    let Executable::Instructions(instructions) = &transaction.instructions else {
        panic!("captured institutional transaction must contain instructions");
    };
    assert_eq!(instructions.len(), 1);
    assert_eq!(&fields[3][..4], &0_u32.to_le_bytes());
    let executable = captured_fields(&fields[3][4..], flags);
    assert_eq!(executable.len(), 1);
    assert_eq!(&executable[0][..8], &1_u64.to_le_bytes());
    let vector = captured_fields(&executable[0][8..], flags);
    assert_eq!(vector.len(), 1);
    let instruction = captured_fields(vector[0], flags);
    assert_eq!(instruction.len(), 2);
    // InstructionBox's FrameContainer is explicitly fixed-width, independent of
    // the enclosing canonical compact-length transaction layout.
    let container = captured_fields(instruction[1], 0);
    assert_eq!(container.len(), 1);
    let frame = norito::core::from_bytes_view(container[0]).unwrap();
    let instruction_fields = captured_fields(frame.as_bytes(), frame.flags());
    let any = instructions[0].as_any();
    if let Some(propose) = any.downcast_ref::<ProposeInstitutionalPaymentV1>() {
        assert_eq!(instruction_fields.len(), 2);
        let terms = captured_fields(instruction_fields[1], flags);
        assert_eq!(terms.len(), 17);
        assert_eq!(propose.terms.account_id.to_string(), expected_payer);
        assert!(
            propose
                .terms
                .account_id
                .controller()
                .single_signatory()
                .is_none()
        );
        inspected_archive_matches(network, expected_payer, terms[5]);
        inspected_archive_matches(
            network,
            &propose.terms.destination_account_id.to_string(),
            terms[8],
        );
        let source_asset = captured_fields(terms[7], flags);
        assert_eq!(source_asset.len(), 3);
        inspected_archive_matches(
            network,
            &propose.terms.source_asset_id.account().to_string(),
            source_asset[0],
        );
        assert_eq!(
            source_asset[1],
            norito::codec::encode_adaptive(propose.terms.source_asset_id.definition())
        );
    } else if let Some(approve) = any.downcast_ref::<ApproveInstitutionalPaymentV1>() {
        assert_eq!(instruction_fields.len(), 3);
        assert_eq!(approve.account_id.to_string(), expected_payer);
        assert!(approve.account_id.controller().single_signatory().is_none());
        inspected_archive_matches(network, expected_payer, instruction_fields[0]);
    } else {
        panic!("fixture must contain an actual native maker or checker instruction");
    }
}

#[test]
fn account_inspection_archive_matches_actual_native_maker_and_checker_payload_fields() {
    let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
    let maker: norito::json::Value = norito::json::from_str(include_str!(
        "../../tests/fixtures/account_inspection/maker.json"
    ))
    .unwrap();
    let network: NetworkId = maker["network_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(maker["network_prefix"].as_u64(), Some(753));
    let payer = maker["terms"]["account_id"].as_str().unwrap();
    let mut count = 0;
    for vector in maker["vectors"].as_array().unwrap() {
        if let Some(payload) = vector["payload_hex"].as_str() {
            check_captured_transaction(&network, &hex::decode(payload).unwrap(), payer);
            count += 1;
        }
    }
    assert_eq!(count, 2);
    let single = inspect(
        &network,
        &body(&network, maker["vectors"][0]["authority"].as_str().unwrap()),
    )
    .unwrap();
    let multisig = inspect(&network, &body(&network, payer)).unwrap();
    // Capture only actual compiled output. SDK frame pins must be taken from
    // this successful test, never derived from a guessed Rust type name.
    let checker: norito::json::Value = norito::json::from_str(include_str!(
        "../../tests/fixtures/account_inspection/checker.json"
    ))
    .unwrap();
    let original = &checker["original_response"]["proposal"]["terms"];
    let network: NetworkId = original["network_id"].as_str().unwrap().parse().unwrap();
    let row = checker["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["operation"].as_str() == Some("approve"))
        .unwrap();
    check_captured_transaction(
        &network,
        &BASE64_STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap(),
        original["account_id"].as_str().unwrap(),
    );
    let treasury_literal = "sorauﾛ1PaQｽGh1ｴ6pAﾜnqｸfJuｿMﾑVqﾏvQﾐﾚｼｾﾋaﾈｳﾊc1ｺﾊ1GGM2D";
    let treasury = inspect(&network, &body(&network, treasury_literal)).unwrap();
    let ControllerProjection::Single {
        algorithm,
        public_key_hex,
    } = &treasury.controller
    else {
        panic!("public treasury fixture must be a direct-key account");
    };
    assert_eq!(*algorithm, "ed25519");
    assert_eq!(
        public_key_hex,
        "8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c"
    );
    let account_frame_schema_hash_hex =
        hex::encode(norito::schema::identity::frame_hash::<AccountId>());
    let single_json = norito::json::to_value(&single).unwrap();
    let multisig_json = norito::json::to_value(&multisig).unwrap();
    let treasury_json = norito::json::to_value(&treasury).unwrap();
    let asset_scopes = capture_asset_scope_syntax(&maker);
    let captured = norito::json!({
        "schema": "iroha.account_inspection.archive_capture.v1",
        "scope": "native account syntax and exact payload-field equality only; no ledger authority or finality",
        "account_frame_schema_hash_hex": account_frame_schema_hash_hex,
        "network_prefix": 753,
        "single": single_json,
        "multisig": multisig_json,
        "treasury": treasury_json,
        "asset_scopes": asset_scopes,
    });
    println!(
        "ACCOUNT_INSPECTION_ARCHIVE_CAPTURE {}",
        norito::json::to_string(&captured).unwrap()
    );
}

#[test]
fn account_inspection_archive_is_exact_typed_canonical_and_ambient_layout_independent() {
    let account = account(0xd1);
    let expected = account_archive(&account).unwrap();
    {
        let _alternate = norito::core::DecodeFlagsGuard::enter(0);
        assert_eq!(account_archive(&account).unwrap(), expected);
        assert_eq!(norito::core::effective_decode_flags(), Some(0));
    }
    assert_ne!(
        account_archive(&super::tests::account(0xd2)).unwrap(),
        expected
    );
    for offset in [4, 5, 6, 31, expected.len() - 1] {
        let mut changed = expected.clone();
        changed[offset] ^= 1;
        assert!(norito::decode_from_bytes::<AccountId>(&changed).is_err());
    }
    let mut trailing = expected.clone();
    trailing.push(0);
    assert!(norito::decode_from_bytes::<AccountId>(&trailing).is_err());
    for length in [0, 39, expected.len() - 1] {
        assert!(norito::decode_from_bytes::<AccountId>(&expected[..length]).is_err());
    }
}

#[test]
fn account_inspection_archive_distinguishes_native_multisig_member_weight_and_quorum() {
    let first = account(0xd3)
        .controller()
        .single_signatory()
        .unwrap()
        .clone();
    let second = account(0xd4)
        .controller()
        .single_signatory()
        .unwrap()
        .clone();
    let third = account(0xd5)
        .controller()
        .single_signatory()
        .unwrap()
        .clone();
    let make = |threshold, other, weight| {
        AccountId::new_multisig(
            MultisigPolicy::new(
                threshold,
                vec![
                    MultisigMember::new(first.clone(), 1).unwrap(),
                    MultisigMember::new(other, weight).unwrap(),
                ],
            )
            .unwrap(),
        )
    };
    let original = make(2, second.clone(), 1);
    let frame = account_archive(&original).unwrap();
    for changed in [
        make(1, second.clone(), 1),
        make(2, second, 2),
        make(2, third, 1),
    ] {
        let response =
            inspect(&network(0xd6), &body(&network(0xd6), &changed.to_string())).unwrap();
        assert_ne!(
            BASE64_STANDARD
                .decode(response.account_id_norito_base64)
                .unwrap(),
            frame
        );
    }
}

#[test]
fn account_inspection_archive_refuses_oversize_before_output_allocation() {
    let members = (1_u16..=128)
        .map(|n| {
            let key =
                KeyPair::try_from_seed(n.to_le_bytes().repeat(16), Algorithm::Ed25519).unwrap();
            MultisigMember::new(key.public_key().clone(), 1).unwrap()
        })
        .collect();
    let account = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
    let _canonical = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    // The same bounded native encoder used by production refuses in its counting
    // pass, before reserving a frame. No giant output is constructed by this test.
    assert!(matches!(
        norito::core::to_bytes_bounded(&account, MAX_ACCOUNT_FRAME_BYTES),
        Err(norito::core::BoundedEncodeError::FrameTooLarge { .. })
    ));
    assert!(account_archive(&account).is_err());
}

// Scope literals are native syntax only; no registration, balance or transfer is asserted.
fn capture_asset_scope_syntax(maker: &norito::json::Value) -> Vec<norito::json::Value> {
    use iroha_data_model::asset::{AssetBalanceScope, AssetId};
    use iroha_model_base::topology::DataSpaceId;
    let original: AssetId =
        norito::json::from_value(maker["terms"]["source_asset_id"].clone()).unwrap();
    let mut captures = Vec::new();
    let mut frames = Vec::new();
    for (name, scope) in [
        ("global", AssetBalanceScope::Global),
        (
            "dataspace_zero",
            AssetBalanceScope::Dataspace(DataSpaceId::new(0)),
        ),
        (
            "dataspace_max",
            AssetBalanceScope::Dataspace(DataSpaceId::new(u64::MAX)),
        ),
    ] {
        let asset = AssetId::with_scope(
            original.definition().clone(),
            original.account().clone(),
            scope,
        );
        let literal = asset.canonical_literal();
        assert_eq!(AssetId::parse_literal(&literal).unwrap(), asset);
        let frame = norito::encode_canonical(&asset).unwrap();
        assert_eq!(norito::decode_canonical::<AssetId>(&frame).unwrap(), asset);
        assert!(frame.len() <= 8 * 1024);
        let view = norito::core::from_bytes_view(&frame).unwrap();
        let fields = captured_fields(view.as_bytes(), view.flags());
        assert_eq!(fields.len(), 3);
        assert_eq!(
            fields[0],
            norito::codec::encode_adaptive(original.account())
        );
        assert_eq!(
            fields[1],
            norito::codec::encode_adaptive(original.definition())
        );
        assert_eq!(fields[2], norito::codec::encode_adaptive(&scope));
        let scope_json = norito::json::to_value(&scope).unwrap();
        let scope_decimal = match scope {
            AssetBalanceScope::Global => None,
            AssetBalanceScope::Dataspace(value) => Some(value.as_u64().to_string()),
        };
        let frame_base64 = BASE64_STANDARD.encode(&frame);
        let bare_base64 = BASE64_STANDARD.encode(view.as_bytes());
        let account_bare_base64 = BASE64_STANDARD.encode(fields[0]);
        let definition_bare_base64 = BASE64_STANDARD.encode(fields[1]);
        let scope_bare_base64 = BASE64_STANDARD.encode(fields[2]);
        let frame_schema_hash_hex = hex::encode(norito::schema::identity::frame_hash::<AssetId>());
        captures.push(norito::json!({
            "name": name, "literal": literal, "scope": scope_json, "dataspace_id_decimal": scope_decimal,
            "frame_schema_hash_hex": frame_schema_hash_hex, "frame_base64": frame_base64,
            "bare_base64": bare_base64, "account_bare_base64": account_bare_base64,
            "definition_bare_base64": definition_bare_base64, "scope_bare_base64": scope_bare_base64
        }));
        frames.push(frame);
    }
    assert_ne!(
        frames[0], frames[1],
        "native data space zero remains distinct from Global"
    );
    assert_ne!(frames[1], frames[2]);
    captures
}

#[test]
fn account_inspection_archive_captures_exact_required_literal_prefix_pairs() {
    use sha2::{Digest as _, Sha256};
    use std::collections::BTreeSet;
    let input_bytes =
        include_bytes!("../../tests/fixtures/account_inspection/required-account-inputs.json");
    let input_sha256 = hex::encode(Sha256::digest(input_bytes));
    assert_eq!(
        input_sha256,
        "f76ca522f9b91eea893cc5918793244dbb319d7da7493873db883fd0e30d908e"
    );
    let input: norito::json::Value = norito::json::from_slice(input_bytes).unwrap();
    assert_eq!(
        input["schema"].as_str(),
        Some("cbsi.native_account_capture_inputs.v1")
    );
    let accounts = input["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 46);
    let mut pairs = BTreeSet::new();
    let mut rows = Vec::new();
    let mut accepted = 0usize;
    let mut expected_mismatch_refusals = 0usize;
    let mut unexpected_refusals = 0usize;
    for (input_index, input) in accounts.iter().enumerate() {
        let literal = input["account_id"].as_str().unwrap();
        let prefixes = input["declared_network_prefixes"].as_array().unwrap();
        assert_eq!(
            prefixes.len(),
            1,
            "this exact source has one declared prefix per literal"
        );
        let prefix = u16::try_from(prefixes[0].as_u64().unwrap()).unwrap();
        assert!(pairs.insert((literal.to_owned(), prefix)));
        let declared_networks: BTreeSet<&str> = input["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|source| source["declared_network_id"].as_str())
            .collect();
        assert!(declared_networks.len() <= 1);
        // Eighteen public fixture rows do not declare a network ID. Use an explicit
        // synthetic native test network only for those response-envelope checks;
        // never describe it as an installed/authoritative application network.
        let (network, context_source) = match declared_networks.first() {
            Some(literal) => (
                literal.parse::<NetworkId>().unwrap(),
                "source_declared_network",
            ),
            None => (
                network(0xf1),
                "synthetic_native_test_network_not_application_authority",
            ),
        };
        let declared_network_ids: Vec<String> =
            declared_networks.iter().map(|s| (*s).to_owned()).collect();
        let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(prefix);
        let observed_discriminant = AccountAddress::i105_discriminant(literal).ok();
        let needs_refusal = input["shared_e2e_literal_requires_native_prefix_validation"]
            .as_bool()
            .unwrap();
        let expected_network_id = network.to_string();
        let inspected = inspect(&network, &body(&network, literal));
        let result = match inspected {
            Ok(response) => {
                assert!(
                    !needs_refusal,
                    "mismatched source prefix must not silently rebind its literal"
                );
                assert_eq!(response.account_id, literal);
                assert_eq!(response.network_id, expected_network_id);
                let account = AccountAddress::from_i105(literal)
                    .unwrap()
                    .to_account_id()
                    .unwrap();
                let frame = BASE64_STANDARD
                    .decode(&response.account_id_norito_base64)
                    .unwrap();
                assert!(frame.len() <= MAX_ACCOUNT_FRAME_BYTES);
                assert_eq!(
                    norito::decode_canonical::<AccountId>(&frame).unwrap(),
                    account
                );
                assert_eq!(frame, norito::encode_canonical(&account).unwrap());
                assert_eq!(
                    BASE64_STANDARD.encode(&frame),
                    response.account_id_norito_base64
                );
                assert!(norito::json::to_vec(&response).unwrap().len() <= MAX_RESPONSE_BYTES);
                let fixture_canonical_hex_matches = input["fixture_canonical_hex"]
                    .as_str()
                    .map(|value| value == response.canonical_hex);
                let fixture_public_key_hex_matches = match (
                    &response.controller,
                    input["fixture_public_key_hex"].as_str(),
                ) {
                    (ControllerProjection::Single { public_key_hex, .. }, Some(value)) => {
                        Some(public_key_hex == value)
                    }
                    (_, Some(_)) => Some(false),
                    (_, None) => None,
                };
                let response = norito::json::to_value(&response).unwrap();
                accepted += 1;
                norito::json!({"kind":"accepted", "response":response,
                    "fixture_canonical_hex_matches":fixture_canonical_hex_matches,
                    "fixture_public_key_hex_matches":fixture_public_key_hex_matches})
            }
            Err(error) => {
                if needs_refusal {
                    expected_mismatch_refusals += 1;
                } else {
                    unexpected_refusals += 1;
                }
                let error = error.to_string();
                norito::json!({"kind":"refused", "error":error})
            }
        };
        rows.push(
            norito::json!({"input_index":input_index, "account_id":literal,
            "declared_network_prefix":prefix, "native_literal_discriminant":observed_discriminant,
            "declared_network_ids":declared_network_ids, "inspection_context_source":context_source,
            "inspection_context_network_id":expected_network_id, "result":result}),
        );
    }
    assert_eq!(pairs.len(), 46);
    let account_frame_schema_hash_hex =
        hex::encode(norito::schema::identity::frame_hash::<AccountId>());
    let capture = norito::json!({"schema":"iroha.account_inspection.required_inputs_capture.v1",
        "scope":"actual native syntax for exact supplied literal/prefix pairs; no account existence, permissions, membership, financial proof or finality",
        "input_sha256":input_sha256, "account_frame_schema_hash_hex":account_frame_schema_hash_hex,
        "accepted":accepted, "expected_mismatch_refusals":expected_mismatch_refusals,
        "unexpected_refusals":unexpected_refusals, "rows":rows});
    println!(
        "ACCOUNT_INSPECTION_REQUIRED_INPUTS_CAPTURE {}",
        norito::json::to_json(&capture).unwrap()
    );
    assert_eq!(accepted, 42);
    assert_eq!(expected_mismatch_refusals, 4);
    assert_eq!(unexpected_refusals, 0);
}
