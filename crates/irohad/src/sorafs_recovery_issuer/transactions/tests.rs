//! A prepared order cannot change its purpose, fees or deadline on restart.
use super::super::tests::fixture;
use super::*;
use iroha_data_model::sorafs::pin_registry::ReplicationOrderId;

fn issue(scope: &Scope) -> IssueReplicationOrder {
    IssueReplicationOrder::new(
        ReplicationOrderId::new(ReplicationOrderV1::recovery_id(
            &scope.manifest,
            "REP-ISSUER-1",
        )),
        vec![0x41],
        1,
        500,
    )
}

#[test]
fn lifetime_stays_strictly_inside_both_deadlines() {
    let (_, scope, policy) = fixture();
    let mut order = issue(&scope);
    assert!(envelope(&policy, &scope, &order, 999).is_err());
    assert_eq!(envelope(&policy, &scope, &order, 1_000).unwrap().1, 121_000);
    assert_eq!(
        envelope(&policy, &scope, &order, 299_998).unwrap().1,
        299_999
    );
    assert!(envelope(&policy, &scope, &order, 299_999).is_err());
    order.deadline_epoch = 3;
    assert_eq!(envelope(&policy, &scope, &order, 2_001).unwrap().1, 2_999);
    assert!(envelope(&policy, &scope, &order, 3_000).is_err());
    order.deadline_epoch = u64::MAX;
    assert!(envelope(&policy, &scope, &order, 1_000).is_err());
}

#[test]
fn restart_requires_the_exact_authorized_envelope() {
    let (key, scope, mut policy) = fixture();
    let order = issue(&scope);
    let build = || envelope(&policy, &scope, &order, 1_012).unwrap().0;
    let attempt = Attempt {
        ticket_id: "REP-ISSUER-1".into(),
        planned_at_unix_ms: 1_011,
        height: 9,
        block_hash: [6; 32],
        transaction: build().try_sign(key.private_key()).unwrap(),
    };
    assert_eq!(
        validate_envelope(&policy, &scope, &attempt, &order).unwrap(),
        121_012
    );
    let mut altered = attempt.clone();
    altered.ticket_id.push('X');
    assert!(validate_envelope(&policy, &scope, &altered, &order).is_err());
    let mut substituted = order.clone();
    substituted.order_payload.push(42);
    assert!(validate_envelope(&policy, &scope, &attempt, &substituted).is_err());
    for builder in [
        build().with_instructions([order.clone(), order.clone()]),
        build().set_nonce(std::num::NonZeroU32::MIN).clone(),
        build().set_ttl(Duration::from_secs(121)).clone(),
    ] {
        let mut changed = attempt.clone();
        changed.transaction = builder.try_sign(key.private_key()).unwrap();
        assert!(validate_envelope(&policy, &scope, &changed, &order).is_err());
    }
    let mut unknown = scope.clone();
    unknown.provider[0] ^= 1;
    assert!(validate_envelope(&policy, &unknown, &attempt, &order).is_err());
    policy.fee_payment = FeePaymentIntent::authority(vec![], None);
    assert!(validate_envelope(&policy, &scope, &attempt, &order).is_err());
}
