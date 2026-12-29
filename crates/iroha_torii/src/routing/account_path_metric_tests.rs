use super::*;
#[tokio::test]
async fn invalid_literal_records_endpoint_counter() {
    let telemetry = MaybeTelemetry::for_tests();
    let endpoint = ENDPOINT_ACCOUNTS_TRANSACTIONS_QUERY;
    let literal = "bad@banka.dataspace";
    let reason = AccountId::parse_encoded(literal).unwrap_err().reason();
    let before = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_address_invalid_total
            .with_label_values(&[endpoint, reason])
            .get()
    };
    assert!(parse_account_path_segment(literal, &telemetry, endpoint).is_err());
    let after = {
        let metrics = telemetry.metrics().await;
        metrics
            .torii_address_invalid_total
            .with_label_values(&[endpoint, reason])
            .get()
    };
    assert_eq!(after, before + 1);
}
