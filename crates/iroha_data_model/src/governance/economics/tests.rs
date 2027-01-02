//! Frozen, source-independent conformance tests.
use super::*;

#[test]
fn mandate_validation_and_framing() {
    let m = sample_mandate();
    check_copy_frame(m.rules);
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
        junior: 100,
        earliest: 20,
        deadline: 30,
        settlement: None,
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

#[test]
fn g03_commissioning_tags_and_complete_frames_match_python() {
    // Independent CURRENT-layout examples from test_parliament_economic_wire.py.
    let action = ActionV1::Commission([79; 32]);
    let certificate =
        include_bytes!("../../../../../fixtures/governance/parliament_commission_v1.nrt");
    let stage =
        include_bytes!("../../../../../fixtures/governance/parliament_commissioning_v1.nrt");
    assert_eq!(frame(&action).unwrap().as_slice(), certificate);
    assert_eq!(read_frame::<ActionV1>(certificate), Ok(action));
    assert_eq!(frame(&StageV1::Commissioning).unwrap().as_slice(), stage);
    assert_eq!(read_frame::<StageV1>(stage), Ok(StageV1::Commissioning));
    assert!(read_frame::<ActionV1>(stage).is_err());
}

#[test]
fn i13_full_external_order_fits_the_wire_and_uses_the_last_deadline() {
    use guidance::{SettlementKindV1, SettlementRiskV1, SettlementTermsV1};
    let m = sample_mandate();
    let mandate = m.id().unwrap();
    let actor = |n: u8| {
        AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![n; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    let mut providers: Vec<_> = (10..18).map(actor).collect();
    providers.sort();
    let mut deposits: Vec<_> = (20..36).map(|i| (actor(i), 1)).collect();
    deposits.sort();
    let order = order_id(m.facility, digest(&actor(6)).unwrap(), [39; 16]);
    let mut c = CommitmentV1 {
        mandate,
        order,
        title: [33; 32],
        cluster: [34; 32],
        producer: actor(6),
        buyer: actor(7),
        supplier: actor(8),
        inspector: actor(9),
        groups: [[34; 32], [35; 32], [36; 32], [37; 32]],
        currency: m.currency.clone(),
        purpose: m.purpose,
        terms: [38; 32],
        rights: [39; 32],
        comparison: [40; 32],
        quote_until: 16,
        title_until: 120,
        days: 100,
        due: 105,
        own: 1,
        deposits,
        dealer: 0,
        principal: 160,
        service_provider: providers[0].clone(),
        providers,
        schedule: Vec::new(),
    };
    assert_eq!(c.review_at(), Err(RefusalV1::InvalidTerms));
    // Fill every bounded list. The first claim ends last, and its odd
    // five-height interval rounds up. Ordering by start alone is insufficient.
    for n in 0_u8..16 {
        let id = [50 + n; 32];
        let deadline = 100 - u64::from(n);
        c.schedule.push(ClaimV1 {
            id,
            condition: [70 + n; 32],
            amount: 10,
            junior: 0,
            earliest: 20 + u64::from(n),
            deadline,
            settlement: Some(SettlementTermsV1 {
                mandate,
                order,
                claim: id,
                deadline,
                currency: [90; 32],
                custodian: digest(&m.custodian).unwrap(),
                reviewer: digest(&m.appeal).unwrap(),
                review_at: 103,
                inspector: digest(&c.inspector).unwrap(),
                local: digest(&c.buyer).unwrap(),
                common: digest(&m.auditor).unwrap(),
                foreign: Some(digest(&c.supplier).unwrap()),
                residual_risk: SettlementRiskV1::Foreign,
                kind: SettlementKindV1::Design {
                    target: 10,
                    public_cap: 2,
                    files: [100 + n; 32],
                    rights: [120 + n; 32],
                },
            }),
        });
    }
    assert_eq!(c.review_at(), Ok(103));
    c.validate(&m).unwrap();
    let op = OperationV1 {
        facility: m.facility,
        mandate,
        business: order,
        operation: [150; 32],
        prior: 0,
        action: ActionV1::Apply(c.clone()),
    };
    let wire = frame(&op).unwrap();
    assert!(wire.len() <= MAX_OPERATION_BYTES);
    assert_eq!(read_frame::<OperationV1>(&wire), Ok(op));
    for (due, review) in [(100, 101), (101, 101), (102, 101), (103, 102), (104, 102)] {
        c.due = due;
        assert_eq!(c.review_at(), Ok(review));
        assert_eq!(c.has_commissioning_window(), due >= 102);
    }
    c.due = 99;
    assert_eq!(c.review_at(), Err(RefusalV1::InvalidTerms));
    c.schedule[0].deadline = u64::MAX;
    c.due = u64::MAX;
    assert_eq!(c.review_at(), Err(RefusalV1::Overflow));

    // A very late order still needs room for the exclusive expiry of
    // the first reviewer's finding. The preceding calendar fits exactly.
    let mut m = m;
    m.expires = u64::MAX - 1;
    m.limits.term_blocks = u64::MAX;
    c.due = m.expires;
    c.mandate = m.id().unwrap();
    c.title_until = m.expires;
    c.schedule.truncate(1);
    c.principal = c.schedule[0].amount;
    for (last, expected) in [
        (u64::MAX - 3, Ok(())),
        (u64::MAX - 2, Err(RefusalV1::InvalidTerms)),
    ] {
        c.schedule[0].earliest = last;
        c.schedule[0].deadline = last;
        let date = c.review_at().unwrap();
        assert_eq!(date, last + 1);
        let terms = c.schedule[0].settlement.as_mut().unwrap();
        terms.mandate = c.mandate;
        terms.deadline = last;
        terms.review_at = date;
        assert_eq!(c.validate(&m), expected);
    }
}
