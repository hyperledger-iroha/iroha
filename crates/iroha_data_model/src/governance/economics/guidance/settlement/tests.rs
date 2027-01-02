//! Receipt-bound settlement, replay, refusal atomicity and exact external balances.

use super::{SettlementChangeV1::*, SettlementKindV1::*, SettlementSourceV1::*, *};
use crate::governance::economics::{frame, read_frame};

const LOCAL: Id = [242; 32];
const FOREIGN: Id = [241; 32];
const COMMON: Id = [243; 32];
const CUSTODIAN: Id = [244; 32];
const INSPECTOR: Id = [245; 32];
const OUTSIDE: Id = [246; 32];
const SHELL: Id = [247; 32];
const TITLE: Id = [248; 32];
const REVIEWER: Id = [233; 32];
const DESIGN: SettlementKindV1 = Design {
    target: 12_000_000,
    public_cap: 3_000_000,
    files: [249; 32],
    rights: [250; 32],
};
const DOCK: SettlementKindV1 = Import {
    invoice: 8000,
    substitution: 1000,
    local_due: 12_000,
    local_currency: SHELL,
};
const SILK: SettlementKindV1 = Offset {
    invoice: 12_000,
    allowance_cap: 200,
};

fn terms(kind: SettlementKindV1) -> SettlementTermsV1 {
    SettlementTermsV1 {
        mandate: [230; 32],
        order: [231; 32],
        claim: [232; 32],
        deadline: 20,
        currency: OUTSIDE,
        local: LOCAL,
        common: COMMON,
        foreign: matches!(kind, Import { .. }).then_some(FOREIGN),
        residual_risk: SettlementRiskV1::Local,
        inspector: INSPECTOR,
        custodian: CUSTODIAN,
        reviewer: REVIEWER,
        review_at: 24,
        kind,
    }
}

fn event(book: &SettlementV1, actor: Id, change: SettlementChangeV1) -> SettlementEventV1 {
    let position = u8::try_from(book.history.len() + 1).unwrap();
    let height = if change == Cancel {
        21
    } else {
        book.history.last().map_or(12, |e| e.height)
    };
    let mut evidence = [position; 32];
    evidence[0] = 251;
    SettlementEventV1 {
        operation: [position; 32],
        actor,
        height,
        action: SettlementActionV1 {
            evidence,
            available_at: height,
            expires_at: 22,
            change,
        },
    }
}

fn apply(book: &mut SettlementV1, actor: Id, change: SettlementChangeV1) {
    let entry = event(book, actor, change);
    assert_eq!(
        read_frame::<SettlementEventV1>(&frame(&entry).unwrap()).unwrap(),
        entry
    );
    let evidence = entry.action.evidence;
    assert!(!book.contains_evidence(evidence));
    book.apply(entry).unwrap();
    assert!(book.contains_evidence(evidence));
}

fn refused(book: &mut SettlementV1, actor: Id, change: SettlementChangeV1, reason: R) {
    let before = book.clone();
    assert_eq!(book.apply(event(book, actor, change)), Err(reason));
    assert_eq!(*book, before);
}

fn approved(kind: SettlementKindV1) -> SettlementV1 {
    let mut b = SettlementV1::new(terms(kind)).unwrap();
    assert!(b.is_empty());
    assert_eq!(b.terms(), &terms(kind));
    let consent = b.terms().consent().unwrap();
    apply(&mut b, LOCAL, consent);
    apply(&mut b, COMMON, consent);
    if b.terms().foreign.is_some() {
        apply(&mut b, FOREIGN, consent);
    }
    b
}

fn pledge(title: Id, amount: u64, source: SettlementSourceV1) -> SettlementChangeV1 {
    Pledge {
        owner: title,
        title,
        amount,
        currency: OUTSIDE,
        source,
    }
}

#[test]
fn i06_seventy_five_yards_and_public_purchase_require_independent_rights() {
    let mut b = approved(DESIGN);
    for yard in 1..=75 {
        apply(&mut b, CUSTODIAN, pledge([yard; 32], 120_000, Final));
    }
    let view = b.view().unwrap();
    assert_eq!((view.buyers, view.gap), (75, 3_000_000));
    refused(&mut b, CUSTODIAN, Finalize, R::Pending);
    refused(
        &mut b,
        CUSTODIAN,
        pledge(TITLE, 3_000_001, Public),
        R::Limit,
    );
    refused(
        &mut b,
        CUSTODIAN,
        pledge(TITLE, 3_000_000, Guarantee),
        R::InvalidTerms,
    );
    apply(&mut b, CUSTODIAN, pledge(TITLE, 3_000_000, Public));
    refused(&mut b, CUSTODIAN, Finalize, R::Evidence);
    let reproduction = Reproduce {
        files: [249; 32],
        rights: [250; 32],
    };
    refused(&mut b, CUSTODIAN, reproduction, R::Unauthorized);
    for (files, rights) in [([0; 32], [250; 32]), ([249; 32], [0; 32])] {
        refused(&mut b, INSPECTOR, Reproduce { files, rights }, R::Evidence);
    }
    apply(&mut b, INSPECTOR, reproduction);
    refused(&mut b, INSPECTOR, reproduction, R::Duplicate);
    apply(&mut b, CUSTODIAN, Finalize);
    assert_eq!(b.view().unwrap().public, 3_000_000);
    assert_eq!(b.active_titles().count(), 76);
    assert!(b.backed());
    refused(&mut b, CUSTODIAN, Finalize, R::Closed);
    let bytes = norito::to_bytes(&b).unwrap();
    let restored: SettlementV1 = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(b, restored);
    assert!(restored.backed());
    let mut tampered = restored;
    tampered.history.swap(0, 2);
    assert_eq!(tampered.view(), Err(R::Pending));
    assert!(!tampered.backed());
}

#[test]
fn i07_discount_or_future_claim_cannot_supply_irreversible_delivery() {
    let kind = Import {
        invoice: 1_200_000,
        substitution: 0,
        local_due: 0,
        local_currency: SHELL,
    };
    for source in [Final, Guarantee] {
        let mut b = approved(kind);
        apply(&mut b, CUSTODIAN, pledge(TITLE, 1_176_000, Final));
        let missing = b.view().unwrap().gap;
        assert_eq!(missing, 24_000);
        assert_eq!(super::super::mul_ceil(missing, 1, 100).unwrap(), 240);
        refused(
            &mut b,
            CUSTODIAN,
            pledge([1; 32], missing, Unsettled),
            R::Evidence,
        );
        refused(&mut b, CUSTODIAN, Finalize, R::Pending);
        apply(&mut b, CUSTODIAN, pledge([1; 32], missing, source));
        assert!(!b.backed());
        apply(&mut b, CUSTODIAN, Finalize);
        assert!(b.backed());
        apply(&mut b, CUSTODIAN, Cancel);
        assert!(b.cancelled());
        assert!(!b.backed());
        assert_eq!(b.active_titles().collect::<Vec<_>>(), vec![TITLE, [1; 32]]);
        refused(&mut b, CUSTODIAN, Cancel, R::Closed);
        refused(&mut b, CUSTODIAN, Finalize, R::Closed);
    }
}

#[test]
fn i13_four_consent_pairs_still_need_both_distinct_currencies() {
    for local in [false, true] {
        for common in [false, true] {
            let mut b = SettlementV1::new(terms(DOCK)).unwrap();
            let consent = b.terms().consent().unwrap();
            apply(&mut b, FOREIGN, consent);
            if common {
                apply(&mut b, COMMON, consent);
            }
            if local {
                apply(&mut b, LOCAL, consent);
            }
            let shipping = pledge(TITLE, 6400, Final);
            if !(local && common) {
                refused(&mut b, CUSTODIAN, shipping, R::Pending);
                continue;
            }
            refused(&mut b, LOCAL, consent, R::Duplicate);
            refused(&mut b, COMMON, shipping, R::Unauthorized);
            apply(&mut b, CUSTODIAN, shipping);
            let view = b.view().unwrap();
            assert_eq!((view.due, view.gap, view.local_gap), (7000, 600, 12_000));
            refused(&mut b, CUSTODIAN, pledge(TITLE, 400, Final), R::Duplicate);
            apply(&mut b, CUSTODIAN, pledge([1; 32], 400, Final));
            refused(&mut b, CUSTODIAN, pledge([1; 32], 400, Final), R::Duplicate);
            apply(&mut b, CUSTODIAN, pledge([2; 32], 200, Final));
            refused(&mut b, CUSTODIAN, pledge([3; 32], 12_000, Final), R::Limit);
            refused(&mut b, CUSTODIAN, Finalize, R::Pending);
            let payment = |currency| Pledge {
                currency,
                title: [3; 32],
                owner: [23; 32],
                amount: 12_000,
                source: Final,
            };
            refused(&mut b, CUSTODIAN, payment([0; 32]), R::Currency);
            apply(&mut b, CUSTODIAN, payment(SHELL));
            apply(&mut b, CUSTODIAN, Finalize);
            assert!(b.backed());
        }
    }
}

fn inspect(passed: bool) -> SettlementChangeV1 {
    InspectParts {
        title: TITLE,
        value: 10_000,
        allowance: 200,
        passed,
    }
}

#[test]
fn i15_assignment_inspection_and_discharge_replay() {
    for (assigned, passed) in [(false, false), (true, true), (false, true)] {
        let mut b = approved(SILK);
        apply(
            &mut b,
            CUSTODIAN,
            RegisterParts {
                title: TITLE,
                assigned,
            },
        );
        refused(
            &mut b,
            LOCAL,
            AcceptParts { title: TITLE },
            if assigned { R::Conflict } else { R::Pending },
        );
        apply(&mut b, INSPECTOR, inspect(passed));
        let accept = AcceptParts { title: TITLE };
        if assigned || !passed {
            refused(
                &mut b,
                LOCAL,
                accept,
                if assigned { R::Conflict } else { R::Evidence },
            );
            assert_eq!(b.view().unwrap().due, 12_000);
            continue;
        }
        let entry = event(&b, LOCAL, accept);
        apply(&mut b, LOCAL, accept);
        let mut b: SettlementV1 = read_frame(&frame(&b).unwrap()).unwrap();
        assert_eq!(b.apply(entry), Err(R::Duplicate));
        refused(&mut b, LOCAL, accept, R::Duplicate);
        refused(&mut b, CUSTODIAN, Assign { title: TITLE }, R::Conflict);
        let view = b.view().unwrap();
        assert_eq!(
            (view.due, view.discharged, view.allowance),
            (1800, 10_200, 200)
        );
        assert_eq!(view.due + view.discharged, 12_000);
        refused(&mut b, CUSTODIAN, Finalize, R::Pending);
        apply(&mut b, CUSTODIAN, pledge([2; 32], 1800, Guarantee));
        apply(&mut b, CUSTODIAN, Finalize);
        assert!(b.backed());
        assert_eq!(b.view().unwrap().due, 1800);
    }
}

#[test]
fn i15_fresh_assignment_and_acceptance_compete_in_both_orders() {
    for assigning_first in [false, true] {
        let mut b = approved(SILK);
        apply(
            &mut b,
            CUSTODIAN,
            RegisterParts {
                title: TITLE,
                assigned: false,
            },
        );
        apply(&mut b, INSPECTOR, inspect(true));
        let mut pair = [
            (LOCAL, AcceptParts { title: TITLE }),
            (CUSTODIAN, Assign { title: TITLE }),
        ];
        if assigning_first {
            pair.reverse();
        }
        let [(first_actor, first), (second_actor, second)] = pair;
        apply(&mut b, first_actor, first);
        refused(&mut b, second_actor, second, R::Conflict);
        assert_eq!(
            b.view().unwrap().due,
            if assigning_first { 12_000 } else { 1800 }
        );
    }
}

#[test]
fn short_cover_replayed_receipt_and_early_cancellation_fail_closed() {
    let mut b = approved(DOCK);
    let mut e = event(&b, CUSTODIAN, pledge(TITLE, 1, Final));
    e.action.evidence = b.history[0].action.evidence;
    assert_eq!(b.apply(e), Err(R::Duplicate));
    for (available_at, expires_at) in [(13, 21), (12, 20)] {
        let mut e = event(&b, CUSTODIAN, pledge(TITLE, 1, Final));
        e.action.available_at = available_at;
        e.action.expires_at = expires_at;
        assert_eq!(b.apply(e), Err(R::Evidence));
    }
    let mut e = event(&b, CUSTODIAN, Cancel);
    e.action.available_at = 20;
    assert_eq!(b.apply(e), Err(R::Pending));
    e.height = 20;
    assert_eq!(b.apply(e), Err(R::Pending));
    e.height = 11;
    assert_eq!(b.apply(e), Err(R::Stale));
    e.height = 21;
    e.action.change = pledge(TITLE, 1, Final);
    assert_eq!(b.apply(e), Err(R::Expired));
    assert!(b.active_titles().next().is_none());
    apply(&mut b, CUSTODIAN, Cancel);
    assert!(b.cancelled());
}

#[test]
fn independent_roles_and_currency_required_and_cancellation_slot_retained() {
    let mut t = terms(DOCK);
    t.common = t.local;
    assert_eq!(t.validate(), Err(R::Conflict));
    t = terms(DOCK);
    t.currency = SHELL;
    assert_eq!(t.validate(), Err(R::Currency));
    let mut b = approved(SILK);
    for n in 1..=96 {
        apply(
            &mut b,
            CUSTODIAN,
            RegisterParts {
                title: [n; 32],
                assigned: false,
            },
        );
    }
    refused(
        &mut b,
        CUSTODIAN,
        RegisterParts {
            title: TITLE,
            assigned: false,
        },
        R::Capacity,
    );
    for n in 1..=29 {
        apply(&mut b, CUSTODIAN, Assign { title: [n; 32] });
    }
    refused(&mut b, CUSTODIAN, Assign { title: [30; 32] }, R::Capacity);
    apply(&mut b, CUSTODIAN, Cancel);
    assert!(b.cancelled());
}

#[test]
fn i15_cap_and_checked_values_prevent_negative_or_overlarge_offsets() {
    for (value, allowance, reason) in [
        (u64::MAX, 1, R::Overflow),
        (1, 201, R::Limit),
        (12_000, 1, R::Limit),
    ] {
        let mut b = approved(SILK);
        apply(
            &mut b,
            CUSTODIAN,
            RegisterParts {
                title: TITLE,
                assigned: false,
            },
        );
        apply(
            &mut b,
            INSPECTOR,
            InspectParts {
                title: TITLE,
                value,
                allowance,
                passed: true,
            },
        );
        refused(&mut b, LOCAL, AcceptParts { title: TITLE }, reason);
        assert_eq!(b.view().unwrap().due, 12_000);
    }
    for deadline in [0, u64::MAX - 1, u64::MAX] {
        let t = SettlementTermsV1 {
            deadline,
            ..terms(SILK)
        };
        assert_eq!(SettlementV1::new(t), Err(R::InvalidTerms));
    }
}

#[test]
fn i13_three_distinct_institutions_must_accept_the_same_risk_before_pledging() {
    let mut contract = terms(DOCK);
    contract.residual_risk = SettlementRiskV1::Foreign;
    let consent = contract.consent().unwrap();
    for mask in 0..8 {
        let mut book = SettlementV1::new(contract).unwrap();
        for (bit, party) in [(1, LOCAL), (2, COMMON), (4, FOREIGN)] {
            if mask & bit != 0 {
                apply(&mut book, party, consent);
                refused(&mut book, party, consent, R::Duplicate);
            }
        }
        let view = book.view().unwrap();
        assert_eq!(view.foreign, Some(mask & 4 != 0));
        let receipt = pledge(TITLE, 6400, Final);
        if mask == 7 {
            apply(&mut book, CUSTODIAN, receipt);
            let mut replay: SettlementV1 = read_frame(&frame(&book).unwrap()).unwrap();
            assert_eq!(replay.view(), book.view());
            replay.terms.residual_risk = SettlementRiskV1::Local;
            assert_eq!(replay.view(), Err(R::Evidence));
        } else {
            refused(&mut book, CUSTODIAN, receipt, R::Pending);
        }
    }
    let mut empty = SettlementV1::new(contract).unwrap();
    refused(&mut empty, INSPECTOR, consent, R::Unauthorized);
    refused(&mut empty, CUSTODIAN, consent, R::Unauthorized);
    refused(
        &mut empty,
        FOREIGN,
        terms(DOCK).consent().unwrap(),
        R::Evidence,
    );
    for foreign in [Some(CUSTODIAN), Some(COMMON), Some(INSPECTOR), Some(LOCAL)] {
        assert_eq!(
            SettlementTermsV1 {
                foreign,
                ..contract
            }
            .validate(),
            Err(R::Conflict)
        );
    }
    for foreign in [None, Some([0; 32])] {
        assert_eq!(
            SettlementTermsV1 {
                foreign,
                ..terms(DOCK)
            }
            .validate(),
            Err(R::InvalidTerms)
        );
    }
    assert_eq!(
        SettlementTermsV1 {
            residual_risk: SettlementRiskV1::Foreign,
            ..terms(DESIGN)
        }
        .validate(),
        Err(R::InvalidTerms)
    );
    // No foreign invoice and no foreign risk allocation imply no third signature.
    assert_eq!(approved(DESIGN).view().unwrap().foreign, None);
}

#[test]
fn i13_consent_only_history_excludes_a_pledge_and_its_cancellation() {
    let mut b = SettlementV1::new(terms(DOCK)).unwrap();
    assert!(!b.consents_only());
    let consent = b.terms().consent().unwrap();
    for party in [LOCAL, COMMON, FOREIGN] {
        apply(&mut b, party, consent);
        assert!(b.consents_only());
    }
    apply(&mut b, CUSTODIAN, pledge(TITLE, 1, Final));
    assert!(!b.consents_only());
    apply(&mut b, CUSTODIAN, Cancel);
    assert!(!b.consents_only());
    assert!(b.cancelled());
}

#[test]
fn i13_review_terms_bind_the_consents_and_allow_one_complete_finding() {
    let original = terms(SILK);
    let wire =
        include_bytes!("../../../../../../../fixtures/governance/parliament_review_terms_v1.nrt");
    assert_eq!(frame(&original).unwrap().as_slice(), wire);
    assert_eq!(read_frame::<SettlementTermsV1>(wire), Ok(original));

    let consent = original.consent().unwrap();
    for changed in [
        SettlementTermsV1 {
            reviewer: [215; 32],
            ..original
        },
        SettlementTermsV1 {
            review_at: 25,
            ..original
        },
    ] {
        assert_ne!(changed.consent().unwrap(), consent);
        refused(
            &mut SettlementV1::new(changed).unwrap(),
            LOCAL,
            consent,
            R::Evidence,
        );
    }
    for reviewer in [LOCAL, COMMON, FOREIGN, INSPECTOR, CUSTODIAN] {
        assert_eq!(
            SettlementTermsV1 {
                reviewer,
                ..terms(DOCK)
            }
            .validate(),
            Err(R::Conflict)
        );
    }
    assert_eq!(
        SettlementTermsV1 {
            reviewer: [0; 32],
            ..original
        }
        .validate(),
        Err(R::InvalidTerms)
    );
    for review_at in [0, original.deadline, u64::MAX - 1, u64::MAX] {
        assert_eq!(
            SettlementTermsV1 {
                review_at,
                ..original
            }
            .validate(),
            Err(R::InvalidTerms)
        );
    }
    let mut book = SettlementV1::new(SettlementTermsV1 {
        deadline: u64::MAX - 3,
        review_at: u64::MAX - 2,
        ..original
    })
    .unwrap();
    let mut last = event(&book, REVIEWER, Cancel);
    last.height = u64::MAX - 1;
    last.action.available_at = last.height;
    last.action.expires_at = u64::MAX;
    book.apply(last).unwrap();
    assert!(book.cancelled());
}

#[test]
fn i13_review_only_reconciles_the_pledge_after_both_clocks_pass() {
    let mut book = approved(SILK);
    for change in [
        pledge(TITLE, 1, Final),
        Assign { title: TITLE },
        Finalize,
        book.terms().consent().unwrap(),
    ] {
        refused(&mut book, REVIEWER, change, R::Unauthorized);
    }
    apply(&mut book, CUSTODIAN, pledge(TITLE, 1, Final));
    let before = book.clone();
    let mut cancel = event(&book, REVIEWER, Cancel);
    cancel.action.expires_at = 26;
    cancel.height = 24;
    cancel.action.available_at = 24;
    assert_eq!(book.apply(cancel), Err(R::Pending));
    cancel.height = 25;
    assert_eq!(book.apply(cancel), Err(R::Pending));
    assert_eq!(book, before);
    cancel.action.available_at = 25;
    book.apply(cancel).unwrap();
    assert!(book.cancelled());
    assert_eq!(book.active_titles().collect::<Vec<_>>(), vec![TITLE]);
    let mut late = event(&book, CUSTODIAN, Cancel);
    late.height = 25;
    late.action.available_at = 25;
    late.action.expires_at = 26;
    assert_eq!(book.apply(late), Err(R::Closed));
    let mut tampered = book.clone();
    tampered.history.last_mut().unwrap().actor = COMMON;
    assert_eq!(tampered.view(), Err(R::Unauthorized));
    let mut tampered = book.clone();
    tampered.history.last_mut().unwrap().action.available_at = 24;
    assert_eq!(tampered.view(), Err(R::Pending));
    let mut custodian_first = before;
    apply(&mut custodian_first, CUSTODIAN, Cancel);
    cancel.operation = [190; 32];
    cancel.action.evidence = [191; 32];
    assert_eq!(custodian_first.apply(cancel), Err(R::Closed));
}
