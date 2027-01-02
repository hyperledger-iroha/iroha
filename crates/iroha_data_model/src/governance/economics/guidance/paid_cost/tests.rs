//! G03 paid-cost reimbursement book and policy commitments.

use super::*;
use crate::governance::economics::{
    frame, guidance::CostPurposeV1, order_id, read_frame, sample_mandate,
};

fn identity(id: u8) -> Id {
    order_id(sample_mandate().facility, [id + 140; 32], [id; 16])
}

fn application(id: u8, priority: PriorityV1, requested: u64) -> PaidApplicationV1 {
    PaidApplicationV1 {
        order: identity(id),
        receipt: [id + 70; 32],
        producer: [id + 140; 32],
        sector: [10; 32],
        priority,
        requested,
        cost: PaidCostV1 {
            paid: 125,
            sponsored: 0,
            own: 25,
            funded: 0,
            first_loss: 10,
            purpose: CostPurposeV1::Production,
        },
    }
}

fn batch(backed: u64) -> (MandateV1, PaidBatchV1) {
    let mut mandate = sample_mandate();
    let policy = ClearingPolicyV1 {
        deadline: 25,
        expires_at: 60,
        backed,
        own_bp: 2000,
        first_loss_bp: 1000,
        funded_bp: 8000,
        sector: [10; 32],
    };
    mandate.rules.priority = digest(&policy).unwrap();
    let book = PaidBatchV1 {
        mandate: mandate.id().unwrap(),
        policy,
        applications: vec![
            application(1, PriorityV1::Running, 60),
            application(2, PriorityV1::Plant, 100),
            application(3, PriorityV1::Running, 40),
        ],
    };
    (mandate, book)
}

#[test]
fn g03_certified_paid_costs_cannot_spend_a_second_source() {
    for (backed, expected) in [
        (150, [60, 50, 40]),
        (50, [30, 0, 20]),
        (0, [0, 0, 0]),
        (u64::MAX, [60, 100, 40]),
    ] {
        let (mandate, book) = batch(backed);
        book.validate().unwrap();
        let wire = frame(&book).unwrap();
        assert_eq!(read_frame::<PaidBatchV1>(&wire).unwrap(), book);
        assert_eq!(
            read_frame::<ClearingPolicyV1>(&frame(&book.policy).unwrap()),
            Ok(book.policy)
        );
        assert_eq!(
            frame(&read_frame::<PaidBatchV1>(&wire).unwrap()).unwrap(),
            wire
        );
        let fills = book.clear(&mandate, 26).unwrap();
        assert_eq!(
            fills.keys().copied().collect::<Vec<_>>(),
            [identity(1), identity(2), identity(3)]
        );
        assert_eq!(fills.values().copied().collect::<Vec<_>>(), expected);
        assert!(fills.values().sum::<u64>() <= backed);
        assert!(
            book.applications
                .iter()
                .all(|r| fills[&r.order] <= r.requested)
        );
    }
}

#[test]
fn g03_zero_capacity_excludes_sponsored_assets_and_honors_remaining_loss_cover() {
    let (mandate, mut book) = batch(150);
    book.applications[1].cost.sponsored = 125;
    book.applications[1].cost.own = 0;
    book.applications[0].cost.purpose = CostPurposeV1::ExistingAsset;
    book.applications[2].cost.first_loss = 3;
    assert_eq!(
        book.clear(&mandate, 57)
            .unwrap()
            .into_values()
            .collect::<Vec<_>>(),
        [0, 0, 30]
    );
    book.applications[2].cost.funded = 100;
    assert!(book.clear(&mandate, 59).unwrap().values().all(|n| *n == 0));
    book.applications[0].cost.sponsored = 126;
    assert_eq!(book.validate(), Err(RefusalV1::Evidence));
}

#[test]
fn g03_only_positive_plant_awards_require_a_feasible_maturity() {
    // Running costs take the first 100. A single further unit changes the
    // calendar requirement for the entire seal, even for a partial award.
    for term in 1..=3 {
        for backed in [0, 100, 101] {
            let (mut mandate, mut book) = batch(backed);
            mandate.limits.term_blocks = term;
            book.mandate = mandate.id().unwrap();
            let result = book.clear(&mandate, 26);
            if backed > 100 && term < 3 {
                assert_eq!(result, Err(RefusalV1::InvalidTerms));
            } else {
                let fills = result.unwrap();
                assert_eq!(fills[&identity(2)], backed.saturating_sub(100));
                assert_eq!(fills.values().sum::<u64>(), backed);
            }
        }
    }
    // The award may mature after review, but never at the reserved MAX height.
    let (mut mandate, mut book) = batch(101);
    book.policy.deadline = u64::MAX - 6;
    book.policy.expires_at = u64::MAX - 1;
    mandate.review = u64::MAX - 2;
    mandate.expires = mandate.review;
    mandate.limits.term_blocks = 3;
    mandate.rules.priority = digest(&book.policy).unwrap();
    book.mandate = mandate.id().unwrap();
    assert_eq!(book.clear(&mandate, u64::MAX - 5).unwrap()[&identity(2)], 1);
    for late in [u64::MAX - 4, u64::MAX - 3] {
        assert_eq!(book.clear(&mandate, late), Err(RefusalV1::Expired));
    }
}

#[test]
fn g03_positive_awards_leave_time_to_file_choose_and_reserve() {
    let (mut mandate, mut book) = batch(150);
    // A filing in the seal block can close quotes one height later and
    // select the winner the following height. Expiry itself is too late.
    assert_eq!(book.clear(&mandate, 57).unwrap()[&identity(1)], 60);
    for late in [58, 59] {
        assert_eq!(book.clear(&mandate, late), Err(RefusalV1::Expired));
    }
    mandate.review = 28;
    book.mandate = mandate.id().unwrap();
    assert_eq!(book.clear(&mandate, 26).unwrap()[&identity(1)], 60);
    assert_eq!(book.clear(&mandate, 27), Err(RefusalV1::Expired));
    // Reporting only exclusions creates no right to a subsequent filing.
    book.policy.backed = 0;
    mandate.rules.priority = digest(&book.policy).unwrap();
    book.mandate = mandate.id().unwrap();
    assert!(book.clear(&mandate, 28).unwrap().values().all(|&n| n == 0));
}

#[test]
fn g03_rejects_uncommitted_late_or_malformed_books() {
    let (mandate, book) = batch(150);
    assert_eq!(book.clear(&mandate, 25), Err(RefusalV1::Pending));
    assert_eq!(book.clear(&mandate, 60), Err(RefusalV1::Expired));
    let mut bad = book.clone();
    bad.mandate[0] ^= 1;
    assert_eq!(bad.clear(&mandate, 26), Err(RefusalV1::Stale));
    let mut bad = book.clone();
    bad.policy.backed += 1;
    assert_eq!(bad.clear(&mandate, 26), Err(RefusalV1::Stale));
    let mut bad = book.clone();
    bad.applications.swap(1, 2);
    assert_eq!(bad.validate(), Err(RefusalV1::InvalidTerms));
    let mut bad = book.clone();
    bad.applications[1].receipt = bad.applications[0].receipt;
    assert_eq!(bad.validate(), Err(RefusalV1::Duplicate));
    let mut bad = book.clone();
    bad.applications[1].order = bad.applications[0].order;
    assert_eq!(bad.validate(), Err(RefusalV1::Duplicate));
    for edit in [
        PaidApplicationV1 {
            order: [0; 32],
            ..book.applications[0]
        },
        PaidApplicationV1 {
            receipt: [0; 32],
            ..book.applications[0]
        },
        PaidApplicationV1 {
            producer: [0; 32],
            ..book.applications[0]
        },
        PaidApplicationV1 {
            sector: [11; 32],
            ..book.applications[0]
        },
        PaidApplicationV1 {
            cost: PaidCostV1 {
                paid: 0,
                ..book.applications[0].cost
            },
            ..book.applications[0]
        },
    ] {
        let mut bad = book.clone();
        bad.applications[0] = edit;
        assert_eq!(bad.validate(), Err(RefusalV1::Evidence));
    }
    let mut bad = book.clone();
    bad.applications[0].requested = 0;
    assert_eq!(bad.validate(), Err(RefusalV1::InvalidTerms));
    bad.applications.clear();
    assert_eq!(bad.validate(), Err(RefusalV1::InvalidTerms));
}

#[test]
fn g03_terms_deadlines_and_batch_bound_are_enforced_before_distribution() {
    let (mut mandate, mut book) = batch(7);
    for invalid in [
        ClearingPolicyV1 {
            first_loss_bp: 0,
            ..book.policy
        },
        ClearingPolicyV1 {
            own_bp: BASIS + 1,
            ..book.policy
        },
        ClearingPolicyV1 {
            funded_bp: BASIS + 1,
            ..book.policy
        },
        ClearingPolicyV1 {
            sector: [0; 32],
            ..book.policy
        },
        ClearingPolicyV1 {
            expires_at: book.policy.deadline + 1,
            ..book.policy
        },
    ] {
        assert_eq!(invalid.validate(), Err(RefusalV1::InvalidTerms));
    }
    let max = u8::try_from(MAX_PAID_APPLICATIONS).unwrap();
    book.applications = (1..=max)
        .map(|i| application(i, PriorityV1::Running, 1))
        .collect();
    let wire = frame(&book).unwrap();
    assert_eq!(read_frame::<PaidBatchV1>(&wire).unwrap(), book);
    let result = book.clear(&mandate, 26).unwrap();
    assert_eq!(result.values().sum::<u64>(), 7);
    for i in 1..=max {
        assert_eq!(result[&identity(i)], u64::from(i <= 7));
    }
    book.applications
        .push(application(max + 1, PriorityV1::Plant, 1));
    assert_eq!(book.validate(), Err(RefusalV1::Capacity));
    book.applications.truncate(1);
    for (deadline, expires_at) in [(mandate.starts - 1, 60), (25, mandate.expires + 2)] {
        book.policy.deadline = deadline;
        book.policy.expires_at = expires_at;
        mandate.rules.priority = digest(&book.policy).unwrap();
        book.mandate = mandate.id().unwrap();
        assert_eq!(book.clear(&mandate, 26), Err(RefusalV1::InvalidTerms));
    }
}

#[test]
fn g03_full_width_order_ties_and_oversubscribed_sums_do_not_wrap() {
    let (mut mandate, mut book) = batch(u64::MAX);
    book.policy.own_bp = 0;
    book.policy.funded_bp = BASIS;
    mandate.rules.priority = digest(&book.policy).unwrap();
    book.mandate = mandate.id().unwrap();
    book.applications.truncate(2);
    for (i, row) in book.applications.iter_mut().enumerate() {
        row.priority = PriorityV1::Running;
        let mut salt = [0; 16];
        salt[15] = u8::try_from(i + 1).unwrap();
        row.order = order_id(mandate.facility, row.producer, salt);
        row.requested = u64::MAX;
        row.cost.paid = u64::MAX;
        row.cost.own = 0;
        row.cost.first_loss = u64::MAX;
    }
    let fills = book.clear(&mandate, 26).unwrap();
    assert_eq!(
        fills.values().copied().collect::<Vec<_>>(),
        [u64::MAX / 2 + 1, u64::MAX / 2]
    );
    assert_eq!(fills.values().sum::<u64>(), u64::MAX);
}

#[test]
fn g03_an_award_names_an_order_only_its_producer_can_file() {
    let (mandate, book) = batch(150);
    let mut other_producer = book.clone();
    other_producer.applications[0].producer = [9; 32];
    let mut other_facility = book.clone();
    other_facility.applications[0].order =
        order_id([98; 32], book.applications[0].producer, [1; 16]);
    let mut unbound = book.clone();
    unbound.applications[0].order = [1; 32];
    for bad in [other_producer, other_facility, unbound] {
        bad.validate().unwrap();
        assert_eq!(bad.clear(&mandate, 26), Err(RefusalV1::Evidence));
    }
    book.clear(&mandate, 26).unwrap();
}
