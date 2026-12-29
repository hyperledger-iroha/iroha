use super::iso_bridge_body_limit;

#[test]
fn body_limit_is_positive_and_capped_by_transaction_limit() {
    assert_eq!(iso_bridge_body_limit(1024 * 1024, 64_000_000), 1024 * 1024);
    assert_eq!(iso_bridge_body_limit(128_000_000, 64_000_000), 64_000_000);
    assert_eq!(iso_bridge_body_limit(0, 64_000_000), 1);
}
