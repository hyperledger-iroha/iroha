//! Frozen, source-independent conformance tests.
use super::*;

#[test]
fn mandate_validation_and_framing() {
    let m = sample_mandate();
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
