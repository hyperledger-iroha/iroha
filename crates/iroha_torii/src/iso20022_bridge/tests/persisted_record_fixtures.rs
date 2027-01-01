fn persisted_record_native_settlement_fixture(
    runtime: &Iso20022BridgeRuntime,
    mut payload: TransactionPayload,
    intent: &iroha_data_model::isi::SettleAtomic,
) -> IsoNativeBusinessSettlement {
    use iroha_data_model::{
        block::consensus::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1},
        nexus::FeeDebitSource,
        transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionEntrypoint},
    };
    payload.creation_time_ms = 500;
    payload.nonce = None;
    let asset: AssetDefinitionId = sample_asset_definition_literal().parse().unwrap();
    let amount = Quantity::from(1_u32);
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset.clone(),
            amount.clone(),
        )],
        None,
    );
    let signed = runtime.sign_transaction_payload(payload.clone()).unwrap();
    let tx_bytes_len = iroha_data_model::transaction::fee_metered_bytes(&signed).unwrap();
    let input = TransactionEntrypoint::External(signed);
    let fee = NexusFeeReceipt {
        version: NexusFeeReceipt::VERSION,
        source_id: *iroha_crypto::Hash::from(input.hash()).as_ref(),
        dataspace_id: DataSpaceId::new(0),
        lane_id: LaneId::new(0),
        block_height: 2,
        debit_source: FeeDebitSource::Account(payload.authority.clone()),
        fee_asset_id: asset,
        program_revision: None,
        lease_id: None,
        fee_amount: amount.clone(),
        settlement: NexusFeeSettlementV1::Burn,
        schedule: NexusFeeScheduleInputs {
            tx_bytes_len: tx_bytes_len.try_into().unwrap(),
            instruction_count: 1,
            gas_used: 0,
            base_fee: amount,
            per_byte_fee: Quantity::zero(),
            per_instruction_fee: Quantity::zero(),
            per_gas_unit_fee: Quantity::zero(),
        },
    };
    fee.validate_for_network_input(&input, 2).unwrap();
    let projected = native_projection_fixture(runtime, payload, intent);
    let receipt = projected.receipt().unwrap();
    IsoNativeBusinessSettlement::from_canonical_projection(
        projected.transaction_hash,
        &receipt,
        Some(&fee),
    )
    .unwrap()
}

// Regenerate with UPDATE_ISO_RECORD_FIXTURES=1 cargo test -p iroha_torii --lib persisted_record_writer_fixtures
#[test]
fn persisted_record_writer_fixtures() {
    let store = TempDir::new().unwrap();
    let mut config = sample_config();
    config.store_dir = Some(store.path().to_path_buf());
    let (mut runtime, _reference) = payment_runtime_with_bic_reference(config);
    let native_id = "native_payment";
    let pending_id = "pending_native";
    let report_id = "reported_return";
    let pending_report_id = "pending_return";
    let empty_id = "null_context";
    let (payload, context, intent) = native_journal_fixture();
    let settlement = persisted_record_native_settlement_fixture(&runtime, payload, &intent);
    // The counterparty sends the returns, the originator every payment.
    let key = |id: &str| {
        if id == report_id || id == pending_report_id {
            counterparty_message(id)
        } else {
            originator_message(id)
        }
    };

    for (id, family) in [
        (native_id, "pacs.008"),
        (pending_id, "pacs.008"),
        (report_id, "pacs.004"),
        (pending_report_id, "pacs.004"),
        (empty_id, "pacs.008"),
    ] {
        let mut metadata = inbound_metadata(id, family);
        metadata.payload_hash = Some(sha256_hex(id.as_bytes()));
        let mut parties = runtime.compatibility_test_parties(&metadata);
        if family == "pacs.004" {
            parties.admitting_participant_id = parties.counterparty_participant_id.clone();
            parties.admitting_operator_key = runtime
                .participants_by_key
                .iter()
                .find(|(_, participant)| participant.id == parties.counterparty_participant_id)
                .unwrap()
                .0
                .to_string();
        }
        assert_eq!(
            runtime.admit_authenticated_inbound(id, &metadata, parties),
            Ok(key(id))
        );
    }
    assert!(runtime.update_message_context(&key(native_id), context.clone()));
    assert!(runtime.bind_transaction_hash(&key(native_id), &settlement.transaction_hash));
    let request = runtime.native_payment_requests().unwrap().remove(0);
    runtime
        .publish_native_payment_projection(
            &request,
            Some(IsoNativeCarrierOutcome {
                height: 2,
                applied: true,
                rejection: None,
            }),
            Some(settlement),
            false,
        )
        .unwrap();
    // Attaching the intent changes the record while preserving its admission status.
    assert!(runtime.update_message_context(&key(pending_id), context));

    for (original, report) in [(native_id, report_id), (pending_id, pending_report_id)] {
        let parsed = reported_return_message(original, report, "5.00", "USD");
        runtime
            .apply_inbound_lifecycle_message_with_status(&key(report), "pacs.004", &parsed)
            .unwrap();
    }
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/iso20022/persisted_records");
    let regenerate = std::env::var("UPDATE_ISO_RECORD_FIXTURES").as_deref() == Ok("1");
    if regenerate {
        fs::create_dir_all(&directory).unwrap();
    }
    let check_fixture = |name: &str, json: &str| {
        let path = directory.join(name);
        if regenerate {
            fs::write(&path, json).unwrap();
        }
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            json,
            "{}",
            path.display()
        );
    };
    for id in [
        native_id,
        pending_id,
        report_id,
        pending_report_id,
        empty_id,
    ] {
        let mut record = runtime.records.get(&key(id)).unwrap().clone();
        // The journal uses wall-clock admission times, which must be fixed for golden bytes.
        for (index, entry) in record.status_history.iter_mut().enumerate() {
            entry.updated_at = SystemTime::UNIX_EPOCH + Duration::from_millis(1000 + index as u64);
        }
        record.updated_at = record.status_history.last().unwrap().updated_at;
        if id == pending_id {
            record.updated_at += Duration::from_millis(30);
        }
        record.replay_expires_at = record.updated_at + Duration::from_secs(60);
        assert!(runtime.persist_record_candidate(&key(id), &record));
        let json = fs::read_to_string(
            store
                .path()
                .join("messages")
                .join(message_filename(&key(id))),
        )
        .unwrap();
        let value: JsonValue = norito::json::from_str(&json).unwrap();
        let (restored_id, restored) =
            persisted_record_from_value(&value).expect("read writer output");
        assert_eq!(restored_id, key(id));
        assert_eq!(persisted_record_json(&key(id), &restored).unwrap(), json);
        assert_eq!(
            value["context"]["native_payment"].is_object(),
            id == native_id || id == pending_id
        );
        assert_eq!(
            value["context"]["reported_return"].is_object(),
            id == report_id || id == pending_report_id
        );
        if id == native_id {
            assert!(value["context"]["native_payment"]["carrier"].is_object());
            assert!(
                value["context"]["native_payment"]["business_settlement"]["nexus_fee_frame"]
                    .is_string()
            );
        } else if id == pending_id {
            let payment = &value["context"]["native_payment"];
            assert!(payment["intent_frame"].is_string());
            assert!(payment["carrier"].is_null());
            assert!(payment["business_settlement"].is_null());
            assert!(value["transaction_hash"].is_null());
        } else if id == pending_report_id {
            let report = &value["context"]["reported_return"];
            assert_eq!(report["disposition"].as_str(), Some("pending_original"));
            assert_eq!(report["original_message_id"].as_str(), Some(pending_id));
            assert!(report["original_payload_hash"].is_string());
            assert!(report["original_transaction_hash"].is_null());
        } else if id == report_id {
            assert_eq!(
                value["context"]["reported_return"]["disposition"].as_str(),
                Some("external_report")
            );
        }
        check_fixture(&format!("{id}.json"), &json);
        runtime.records.insert(key(id), record);
    }
    runtime.try_persist_audit_index().unwrap();
    let index_json = fs::read_to_string(
        store
            .path()
            .join(ISO_PERSISTED_AUDIT_DIR)
            .join(ISO_PERSISTED_AUDIT_INDEX_FILE),
    )
    .unwrap();
    let index: JsonValue = norito::json::from_str(&index_json).unwrap();
    assert_eq!(index["record_count"].as_u64(), Some(5));

    let export = TempDir::new().unwrap();
    let (_, export_dir) = prepare_iso_persistence_layout(None, Some(export.path())).unwrap();
    runtime.audit_export_dir = export_dir;
    // The exported anchor binds the relative store path used by the offline consumers.
    runtime.store_dir = Some(PathBuf::from("store"));
    runtime
        .persist_external_audit_export(&index, &index_json)
        .unwrap();
    let exported_index =
        fs::read_to_string(export.path().join(ISO_PERSISTED_AUDIT_INDEX_FILE)).unwrap();
    check_fixture(ISO_PERSISTED_AUDIT_INDEX_FILE, &exported_index);
    let latest =
        fs::read_to_string(export.path().join(ISO_AUDIT_EXPORT_LATEST_ANCHOR_FILE)).unwrap();
    let digest = audit_index_digest(&index).unwrap();
    let immutable = export
        .path()
        .join(ISO_AUDIT_EXPORT_ANCHOR_DIR)
        .join(format!("{digest}.notary.json"));
    assert_eq!(fs::read_to_string(immutable).unwrap(), latest);
    check_fixture(ISO_AUDIT_EXPORT_LATEST_ANCHOR_FILE, &latest);
}
