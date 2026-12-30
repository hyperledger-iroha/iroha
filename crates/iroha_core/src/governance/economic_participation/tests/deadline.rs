//! E1.2 gives the panel standing when a supported petition goes unanswered.

use super::*;

#[test]
fn missed_decision_deadline_allows_panel_hearing_without_party_appeal() {
    let (mut s, case) = setup_case(true, Some(4));
    let step = |step| petition(case, step);
    s.apply(&account(10), 3, step(Step::File(Box::new(filing()))))
        .unwrap();
    s.apply(&account(16), 4, step(Step::Support)).unwrap();
    s.apply(&account(3), 8, step(Step::Defer([7; 32]))).unwrap();
    let status = s.petition_status(case).unwrap();
    assert_eq!(
        (status.decision_by, status.appeal_from, status.appeal_until),
        (13, 14, 19)
    );
    let order = digest(&(case, status.decision_by)).unwrap();
    let remedy = step(Step::OrderHearing(order));
    refuse(&mut s, &account(5), 13, remedy.clone(), Error::Pending);

    // Neither the principal nor the speaker appeals. The panel may act on
    // the first block after the extended deadline through the last inclusive.
    s.apply(&account(5), 14, remedy.clone()).unwrap();
    let mut s = restart(&s);
    assert_eq!(s.petition_status(case).unwrap().phase, Phase::DecisionDue);
    assert_eq!(s.unreserved_investigation_cash(), Ok(30));
    refuse(&mut s, &account(5), 15, remedy.clone(), Error::Duplicate);
    refuse(&mut s, &account(4), 15, remedy.clone(), Error::Conflict);
    refuse(
        &mut s,
        &account(6),
        15,
        step(Step::OrderHearing(digest(&(case, 8_u64)).unwrap())),
        Error::Evidence,
    );
    refuse(&mut s, &account(6), 20, remedy.clone(), Error::Expired);
    let ordered = s.apply(&account(6), 19, remedy).unwrap();
    assert_eq!(ordered.transfer, None);
    let s = restart(&s);
    let status = s.petition_status(case).unwrap();
    assert_eq!(status.phase, Phase::Hearing);
    assert_eq!(status.appeal, None);
    assert_eq!(status.order, Some(order));
    assert_eq!(s.unreserved_investigation_cash(), Ok(0));
    assert_eq!(s.escrow_balance(), Ok(30));
}

#[test]
fn party_appeal_supersedes_partial_deadline_endorsements() {
    let (mut s, case) = setup_case(true, None);
    let step = |step| petition(case, step);
    s.apply(&account(10), 3, step(Step::File(Box::new(filing()))))
        .unwrap();
    let deadline = step(Step::OrderHearing(digest(&(case, 8_u64)).unwrap()));
    // A missed support threshold or a reasoned refusal is not agenda silence.
    refuse(&mut s, &account(4), 9, deadline.clone(), Error::Pending);
    s.apply(&account(16), 4, step(Step::Support)).unwrap();
    let mut declined = restart(&s);
    declined
        .apply(&account(3), 8, step(Step::Refuse([11; 32])))
        .unwrap();
    refuse(
        &mut declined,
        &account(4),
        9,
        deadline.clone(),
        Error::Pending,
    );
    refuse(
        &mut s,
        &account(3),
        9,
        deadline.clone(),
        Error::Unauthorized,
    );
    s.apply(&account(4), 9, deadline.clone()).unwrap();
    let mut silent = restart(&s);
    silent.apply(&account(16), 15, step(Step::Lapse)).unwrap();
    assert_eq!(restart(&silent).unreserved_investigation_cash(), Ok(30));

    let appeal = [17; 32];
    s.apply(&account(11), 14, step(Step::Appeal(appeal)))
        .unwrap();
    let mut s = restart(&s);
    assert_eq!(s.petition_status(case).unwrap().order, None);
    refuse(&mut s, &account(5), 15, deadline, Error::Evidence);
    let remedy = step(Step::OrderHearing(digest(&(case, appeal)).unwrap()));
    s.apply(&account(5), 15, remedy.clone()).unwrap();
    assert_eq!(s.petition_status(case).unwrap().phase, Phase::Appealed);
    assert_eq!(s.unreserved_investigation_cash(), Ok(30));
    s.apply(&account(4), 16, remedy).unwrap();
    assert_eq!(restart(&s).unreserved_investigation_cash(), Ok(0));
}
