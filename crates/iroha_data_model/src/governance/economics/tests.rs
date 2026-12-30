//! Frozen, source-independent conformance tests.
use super::*;

#[test]
fn mandate_validation_and_framing() {
    let m = sample_mandate();
    check_copy_frame(m.rules);
    let id = m.id().unwrap();
    let mut encoded = frame(&m).unwrap();
    assert_eq!(read_frame::<MandateV1>(&encoded), Ok(m.clone()));
    assert!(read_frame::<CommitmentV1>(&encoded).is_err());
    encoded.push(0);
    assert!(read_frame::<MandateV1>(&encoded).is_err());
    let mut next = m.clone();
    next.sequence = 2;
    assert_eq!(next.id(), Err(RefusalV1::InvalidTerms));
    next.predecessor = Some(id);
    assert_ne!(next.id().unwrap(), id);
    assert_eq!(next.custody(), m.custody());
    next.limits.gross_issue = 1;
    assert_eq!(next.validate(), Err(RefusalV1::InvalidTerms));
    next.limits.gross_issue = 0;
    next.currency.scale = u32::MAX;
    assert_eq!(next.validate(), Err(RefusalV1::Currency));
    next.currency.scale = 0;
    next.limits.replenishment = u64::MAX;
    assert_eq!(next.validate(), Err(RefusalV1::Overflow));
    next.limits.replenishment = 0;
    next.manager = next.appeal.clone();
    assert_eq!(next.validate(), Err(RefusalV1::Conflict));
    assert!(frame(&vec![0u8; MAX_OPERATION_BYTES]).is_err());
}

#[track_caller]
pub(super) fn check_copy_frame<T>(record: T)
where
    T: Copy
        + Eq
        + core::fmt::Debug
        + norito::NoritoSerialize
        + for<'a> norito::NoritoDeserialize<'a>,
{
    let bytes = frame(&record).unwrap();
    let decoded = read_frame::<T>(&bytes).unwrap();
    assert_eq!(decoded, record);
    assert_eq!(frame(&decoded).unwrap(), bytes);
}

#[test]
fn order_records_are_copy_and_round_trip() {
    let claim = ClaimV1 {
        id: [1; 32],
        condition: [2; 32],
        amount: 1_000,
        earliest: 20,
        deadline: 30,
    };
    check_copy_frame(claim);
    for fx in [None, Some([7; 32])] {
        check_copy_frame(QuoteV1 {
            application: [3; 32],
            group: [4; 32],
            dealer: 500,
            protection: 200,
            fee: 5,
            valid_until: 10,
            rights: [5; 32],
            evidence: [6; 32],
            fx,
        });
    }
    check_copy_frame(ReleaseV1 {
        claim: claim.id,
        condition: claim.condition,
        inspection: [8; 32],
        accepted: true,
    });
    check_copy_frame(RecoveryV1 {
        valuation: [9; 32],
        outstanding: 800,
        protected: 200,
    });
}
