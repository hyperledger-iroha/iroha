use super::*;

#[test]
fn defaults_are_nonzero_ordered_and_preserved() {
    let user = Sccp::default();
    let actual = user.parse();

    assert_eq!(
        actual.max_proof_bytes_per_proof,
        defaults::zk::sccp::MAX_PROOF_BYTES_PER_PROOF
    );
    assert_eq!(
        actual.max_pending_outbound_messages,
        defaults::zk::sccp::MAX_PENDING_OUTBOUND_MESSAGES
    );
    assert_eq!(
        actual.max_pending_outbound_payload_bytes,
        defaults::zk::sccp::MAX_PENDING_OUTBOUND_PAYLOAD_BYTES
    );
    assert!(actual.max_proofs_per_transaction <= actual.max_proofs_per_block);
    assert!(actual.max_proof_bytes_per_proof <= actual.max_proof_bytes_per_transaction);
    assert!(actual.max_proof_bytes_per_transaction <= actual.max_proof_bytes_per_block);
    assert!(
        actual.max_bls_signer_contributions_per_transaction
            <= actual.max_bls_signer_contributions_per_block
    );
}

#[test]
fn rejects_byte_limits_outside_the_exact_json_integer_range() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let maximum = iroha_data_model::bridge::SCCP_V1_JSON_SAFE_INTEGER_MAX;
    let exact = NonZeroU64::new(maximum).expect("JSON-safe maximum is nonzero");
    let over = NonZeroU64::new(maximum + 1).expect("one above maximum is nonzero");
    let mut boundary = Sccp::default();
    boundary.max_pending_outbound_messages = exact;
    boundary.max_pending_outbound_payload_bytes = exact;
    boundary.max_proof_bytes_per_proof = exact;
    boundary.max_proof_bytes_per_transaction = exact;
    boundary.max_proof_bytes_per_block = exact;
    boundary.max_native_header_bytes_per_transaction = exact;
    boundary.max_native_header_bytes_per_block = exact;
    let _ = boundary.parse();

    let mutations: [fn(&mut Sccp, NonZeroU64); 7] = [
        |value, limit| value.max_pending_outbound_messages = limit,
        |value, limit| value.max_pending_outbound_payload_bytes = limit,
        |value, limit| value.max_proof_bytes_per_proof = limit,
        |value, limit| value.max_proof_bytes_per_transaction = limit,
        |value, limit| value.max_proof_bytes_per_block = limit,
        |value, limit| value.max_native_header_bytes_per_transaction = limit,
        |value, limit| value.max_native_header_bytes_per_block = limit,
    ];
    for mutate in mutations {
        let mut hostile = boundary;
        mutate(&mut hostile, over);
        assert!(
            catch_unwind(AssertUnwindSafe(|| hostile.parse())).is_err(),
            "SCCP byte limit above the JSON-safe maximum must reject"
        );
    }
}

#[test]
#[should_panic(
    expected = "zk.sccp.max_proof_bytes_per_proof must not exceed zk.sccp.max_proof_bytes_per_transaction"
)]
fn rejects_per_proof_limit_above_transaction_limit() {
    let mut limits = Sccp::default();
    limits.max_proof_bytes_per_transaction = NonZeroU64::new(1).expect("one is nonzero");
    let _ = limits.parse();
}

#[test]
#[should_panic(
    expected = "zk.sccp.max_secp256k1_recoveries_per_transaction must not exceed zk.sccp.max_secp256k1_recoveries_per_block"
)]
fn rejects_transaction_work_limit_above_block_limit() {
    let mut limits = Sccp::default();
    limits.max_secp256k1_recoveries_per_transaction = NonZeroU32::new(2).expect("two is nonzero");
    limits.max_secp256k1_recoveries_per_block = NonZeroU32::new(1).expect("one is nonzero");
    let _ = limits.parse();
}
