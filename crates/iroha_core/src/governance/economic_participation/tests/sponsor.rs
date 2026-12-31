//! E1.3. Paying the filing fee is an interest, never a delegation or a vote.

use super::*;
use iroha_data_model::nexus::FeeSponsorProgramId;

fn program(owner: u8) -> FeeSponsorProgramRevisionKey {
    FeeSponsorProgramRevisionKey::new(
        FeeSponsorProgramId::new(account(owner), "filings".parse().unwrap()),
        3,
    )
}

#[test]
fn filing_fee_sponsor_excludes_reviewer_on_delegated_case_after_restart() {
    let (mut civic, case) = setup_case(false, Some(5));
    let mut sponsor = authorization(19);
    sponsor.holder.group = [4; 32];
    // The independent registrar may let standing expire after the filing.
    // That cannot erase the historical conflict at appeal.
    sponsor.valid_through = 2;
    accredit(&mut civic, sponsor);
    civic
        .apply(&account(9), 1, Act::FundInvestigations(30))
        .unwrap();
    let file = petition(case, Step::File(Box::new(filing())));
    let key = program(19);
    let mut ordinary = civic.clone();
    let expected = ordinary.apply(&account(15), 2, file.clone()).unwrap();
    let actual = civic
        .apply_with_filing_sponsor(&account(15), 2, file, Some(&key))
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(civic.filing(case), ordinary.filing(case));
    assert_eq!(civic.petition_status(case).unwrap().support, 1);
    assert!(!civic.retained_accounts().contains(&account(19)));
    let mut civic = restart(&civic);
    for branch in [&mut civic, &mut ordinary] {
        branch
            .apply(&account(16), 3, petition(case, Step::Support))
            .unwrap();
        branch
            .apply(&account(10), 8, petition(case, Step::Appeal([37; 32])))
            .unwrap();
    }
    assert_eq!(ordinary.petition_status(case).unwrap().refusal, None);
    let status = civic.petition_status(case).unwrap();
    assert_eq!(status.refusal, Some(Error::Capacity));
    let review = petition(case, Step::OrderHearing(status.hearing_order().unwrap()));
    ordinary.apply(&account(4), 9, review.clone()).unwrap();
    for reviewer in [4, 5] {
        refuse(
            &mut civic,
            &account(reviewer),
            9,
            review.clone(),
            Error::Conflict,
        );
    }
    civic.apply(&account(6), 9, review).unwrap();
    restart(&civic);
}

#[test]
fn filing_fee_sponsor_requires_standing_and_cannot_be_an_independent_officer() {
    let (mut civic, case) = setup_case(false, None);
    let mut sponsor = authorization(19);
    sponsor.valid_through = 2;
    sponsor.holder.group = [3; 32];
    accredit(&mut civic, sponsor);
    let mut related = authorization(20);
    related.holder.group = [14; 32];
    accredit(&mut civic, related);
    let file = petition(case, Step::File(Box::new(filing())));
    let before = civic.clone();
    for (owner, reason) in [
        (12, Error::Conflict),
        (13, Error::Conflict),
        (14, Error::Conflict),
        (19, Error::Expired),
        (20, Error::Conflict),
        (21, Error::Unauthorized),
    ] {
        assert_eq!(
            civic.apply_with_filing_sponsor(&account(10), 3, file.clone(), Some(&program(owner))),
            Err(reason)
        );
        assert_eq!(civic, before);
    }
    let key = program(19);
    // A paying program does not authorize its owner to submit this petition.
    assert_eq!(
        civic.apply_with_filing_sponsor(&account(19), 2, file.clone(), Some(&key)),
        Err(Error::Unauthorized)
    );
    assert_eq!(civic, before);
    civic
        .apply_with_filing_sponsor(&account(10), 2, file, Some(&key))
        .unwrap();
    let support = petition(case, Step::Support);
    assert_eq!(
        civic.apply_with_filing_sponsor(&account(16), 3, support.clone(), Some(&key)),
        Err(Error::Evidence)
    );
    civic.apply(&account(16), 3, support).unwrap();
    let civic = restart(&civic);
    let status = civic.petition_status(case).unwrap();
    assert_eq!(status.phase, Phase::Refused);
    assert_eq!(status.refusal, Some(Error::Conflict));
    assert_eq!(status.appeal_from, 3);
}
