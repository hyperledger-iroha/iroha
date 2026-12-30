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

#[test]
fn binding_requires_the_exact_implementation_interface_and_table() {
    use iroha_data_model::runtime::definition::BindingV1;
    let catalog = release_catalog().unwrap();
    let mut selection = catalog.baseline.clone();
    assert!(!installed(&selection));
    let addition = catalog
        .additions
        .iter()
        .find(|entry| entry.module == PARLIAMENT_ECONOMICS.module)
        .unwrap();
    let wire = ExecuteEconomicOperationV1::WIRE_ID;
    let binding = BindingV1 {
        wire_id: wire.to_owned(),
        interface: addition.interfaces[wire],
        implementation: addition.implementation,
    };
    selection.bindings.push(binding);
    selection.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    assert!(!installed(&selection));
    selection
        .installed_storage
        .extend(addition.storage.values().copied());
    selection.installed_storage.sort_unstable();
    assert!(installed(&selection));
    let index = selection
        .bindings
        .iter()
        .position(|b| b.wire_id == wire)
        .unwrap();
    selection.bindings[index].interface = addition.implementation;
    assert!(!installed(&selection));
    selection.bindings[index].interface = addition.interfaces[wire];
    selection.bindings[index].implementation = addition.interfaces[wire];
    assert!(!installed(&selection));
}

#[test]
fn preparing_a_mandate_does_not_advance_the_head_or_reset_a_corrupt_row() {
    let mut world = crate::state::World::default();
    let terms = sample_mandate();
    let auth = AuthorizationV1 {
        root: terms.root,
        facility: terms.facility,
        sequence: 1,
        mandate: terms.id().unwrap(),
        predecessor: None,
        action: EconomicActionV1::Grant,
        certificate: [7; 32],
        activated_at: 1,
    };
    let (key, mut row) = prepare_mandate(&world.view(), auth, &terms).unwrap();
    assert_eq!(head(&world.view(), terms.facility), Ok(None));
    assert!(matches!(read_facility(&row, [8; 32]), Err(R::Evidence)));
    world.economic_records.insert(key.clone(), row.clone());
    assert_eq!(
        head(&world.view(), terms.facility),
        Ok(Some((1, auth.mandate)))
    );
    assert_eq!(prepare_mandate(&world.view(), auth, &terms), Err(R::Stale));
    row.push(0);
    world.economic_records.insert(key, row);
    assert_eq!(head(&world.view(), terms.facility), Err(R::InvalidTerms));
    assert_eq!(
        prepare_mandate(&world.view(), auth, &terms),
        Err(R::InvalidTerms)
    );
    assert_eq!(add(u64::MAX, 1), Err(R::Overflow));
    assert_eq!(sub(0, 1), Err(R::Overflow));
}

#[test]
fn an_unqualified_operation_cannot_publish_a_record() {
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let header = iroha_data_model::block::BlockHeader::new(1.try_into().unwrap(), None, None, 0, 0);
    let mut block = state.block(header);
    let mut tx = block.transaction();
    let proposal = crate::governance::economic_authority::tests::example();
    let m = proposal.checked_mandate().unwrap();
    let instruction = ExecuteEconomicOperationV1::new(&OperationV1 {
        facility: m.facility,
        business: m.facility,
        mandate: m.id().unwrap(),
        operation: [4; 32],
        prior: 0,
        action: ActionV1::CreateEconomicAttempt {
            proposal: economics::frame(&proposal).unwrap(),
            attempt_sequence: 0,
        },
    })
    .unwrap();
    assert_eq!(
        instruction.execute(&m.manager, &mut tx),
        Err(refused(R::Closed))
    );
    assert_eq!(head(&*tx.world, m.facility), Ok(None));
    assert!(
        tx.world
            .economic_records
            .get(&format!("operation/{}", hex::encode([4; 32])))
            .is_none()
    );
}
