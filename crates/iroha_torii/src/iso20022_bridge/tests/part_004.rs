#[test]
fn live_profile_records_exact_reference_snapshot_checksum() {
    let first_snapshot = r#"{
        "version":"2024-05-01",
        "source":"GLEIF sample A",
        "entries":[{"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}]
    }"#;
    let second_snapshot = r#"{
        "version":"2024-05-02",
        "source":"GLEIF sample B",
        "entries":[{"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}]
    }"#;
    let first_file = write_snapshot(first_snapshot);
    let second_file = write_snapshot(second_snapshot);
    let payload = swift_pacs008_xml("HDR-SNAPSHOT-1", "123e4567-e89b-12d3-a456-426614174000");
    let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();

    let mut first_config = sample_config();
    first_config.reference_data.bic_lei_path = Some(first_file.path().to_path_buf());
    let first_runtime = Iso20022BridgeRuntime::from_config(&first_config)
        .expect_value()
        .expect_value();
    let first_profile = test_profile(&first_runtime, "swift-cbpr-plus");
    let first_snapshot_id = first_runtime.reference_data().snapshot_id();
    let first_metadata = first_runtime
        .validate_profile_submission(first_profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_value();

    assert_eq!(
        first_metadata.reference_snapshot_id(),
        Some(first_snapshot_id.as_str())
    );

    let mut second_config = sample_config();
    second_config.reference_data.bic_lei_path = Some(second_file.path().to_path_buf());
    let second_runtime = Iso20022BridgeRuntime::from_config(&second_config)
        .expect_value()
        .expect_value();
    let second_profile = test_profile(&second_runtime, "swift-cbpr-plus");
    let second_snapshot_id = second_runtime.reference_data().snapshot_id();
    let second_metadata = second_runtime
        .validate_profile_submission(second_profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_value();

    assert_eq!(
        second_metadata.reference_snapshot_id(),
        Some(second_snapshot_id.as_str())
    );
    assert_ne!(first_snapshot_id, second_snapshot_id);
}
