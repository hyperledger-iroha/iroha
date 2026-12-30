//! Frozen, source-independent conformance tests.
use super::*;

#[test]
fn mandate_validation_and_framing() {
    let m = sample_mandate();
    let id = m.id().unwrap();
    let mut encoded = frame(&m).unwrap();
    assert_eq!(
        encoded.as_slice(),
        include_bytes!("../../../../../fixtures/governance/parliament_funded_v1.nrt")
    );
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

#[test]
fn mandate_requires_a_height_after_expiry() {
    let mut m = sample_mandate();
    m.expires = u64::MAX - 1;
    assert_eq!(m.validate(), Ok(()));
    m.expires = u64::MAX;
    assert_eq!(m.validate(), Err(RefusalV1::InvalidTerms));
}

#[test]
fn prefunding_receipt_is_bound_to_its_exact_request_and_terms() {
    let [(_, m), (_, request), (_, outcome)] = funded_vectors().unwrap();
    assert_eq!(
        request.as_slice(),
        include_bytes!("../../../../../fixtures/governance/parliament_administration_v1.nrt")
    );
    assert_eq!(
        outcome.as_slice(),
        include_bytes!("../../../../../fixtures/governance/parliament_receipt_v1.nrt")
    );
    let m: MandateV1 = read_frame(&m).unwrap();
    let op: OperationV1 = read_frame(&request).unwrap();
    let r: FacilityReceiptV1 = read_frame(&outcome).unwrap();
    assert_eq!(r.request, digest(&op).unwrap());
    assert_eq!(r.mandate, m.id().unwrap());
    assert_eq!(r.totals.custody, m.limits.administration);
    assert_eq!(r.totals.issued, 0);
}

#[test]
fn unknown_funding_discriminant_cannot_select_a_source() {
    let mut encoded = FundingV1::Subscribed.encode();
    assert_eq!(
        FundingV1::decode(&mut &encoded[..]).unwrap(),
        FundingV1::Subscribed
    );
    encoded.fill(0xff);
    assert!(FundingV1::decode(&mut &encoded[..]).is_err());
}
