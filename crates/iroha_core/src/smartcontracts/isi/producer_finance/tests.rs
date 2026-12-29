//! Article 18 candidate transitions. All balances start in minor units.
//! These tests cannot supply a binding Parliament certificate.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};

fn actor(i: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![i; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn order(m: &MandateV1) -> CommitmentV1 {
    let mut providers = vec![actor(11), actor(12)];
    providers.sort();
    CommitmentV1 {
        mandate: m.id().unwrap(),
        order: [101; 32],
        title: [102; 32],
        cluster: [103; 32],
        producer: actor(6),
        buyer: actor(7),
        supplier: actor(8),
        inspector: actor(9),
        groups: [[103; 32], [104; 32], [105; 32], [106; 32]],
        currency: m.currency.clone(),
        purpose: m.purpose,
        terms: [107; 32],
        rights: [108; 32],
        comparison: [109; 32],
        quote_until: 15,
        title_until: 80,
        days: 105,
        due: 150,
        own: 200,
        deposits: 200,
        principal: 800,
        dealer: 600,
        providers,
        service_provider: actor(11),
        schedule: vec![
            ClaimV1 {
                id: [10; 32],
                condition: [110; 32],
                amount: 500,
                earliest: 30,
                deadline: 50,
            },
            ClaimV1 {
                id: [11; 32],
                condition: [111; 32],
                amount: 300,
                earliest: 40,
                deadline: 80,
            },
        ],
    }
}

#[test]
fn i18_loss_room_is_checked_before_work() {
    for (room, expected) in [(599, Err(RefusalV1::Limit)), (600, Ok(()))] {
        let mut m = sample_mandate();
        m.limits.loss = room;
        let mut book = Book::new(&m).unwrap();
        let c = order(&m);
        assert_eq!(book.reserve(&m, &c, 200, 20), expected);
        if expected.is_ok() {
            assert_eq!(
                (book.totals.at_risk, book.totals.undrawn, book.totals.issued),
                (600, 800, 0)
            );
        }
    }
}

#[test]
fn i10_days_title_and_schedule_are_frozen() {
    let m = sample_mandate();
    let mut c = order(&m);
    for days in [90, 91, 105, 180, 181] {
        c.days = days;
        assert_eq!(c.validate(&m).is_ok(), days <= 180);
    }
    c.days = 105;
    c.schedule[1].id = c.schedule[0].id;
    assert_eq!(c.validate(&m), Err(RefusalV1::Duplicate));
    c.schedule.clear();
    assert_eq!(c.validate(&m), Err(RefusalV1::InvalidTerms));
}
