//! Motion-specific officer consent. No vote or certificate is supplied by this test.
use std::collections::BTreeSet;

use super::*;
use crate::governance::economic_authority::tests::{StandIn, example};
use crate::smartcontracts::isi::producer_finance::office::{self, AuthorityRecords};

#[test]
fn c5_acceptance_binds_new_officer_to_one_text_and_round_without_moving_money() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut motion = example().motion;
    motion.root = m.root;
    motion.mandate = frame(&m).unwrap();
    let id = motion.digest().unwrap();
    let operation = OperationV1 {
        facility: m.facility,
        business: m.facility,
        mandate: m.id().unwrap(),
        operation: id,
        prior: 0,
        action: ActionV1::AcceptOffice {
            motion: frame(&motion).unwrap(),
        },
    };
    let officer = &m.custodian;
    // A selected handler alone must not create an acceptance.
    assert_eq!(
        dispatch(&state, 10, officer, &operation),
        Err(refusal(R::Unauthorized))
    );
    let original = summary(state.view().world(), m.facility).unwrap();
    let accepted = |id: Id, who: &AccountId| {
        office::Retained(state.view().world())
            .acceptance(id, who)
            .unwrap()
    };
    assert_eq!(accepted(id, officer), None);
    {
        let _unit_only = StandIn::new();
        for who in [&m.manager, &actor(12)] {
            assert_eq!(
                dispatch(&state, 10, who, &operation),
                Err(refusal(R::Unauthorized))
            );
        }
        let mut changed = motion.clone();
        changed.constitution.as_mut().unwrap().round += 1;
        let other = changed.digest().unwrap();
        let altered = OperationV1 {
            action: ActionV1::AcceptOffice {
                motion: frame(&changed).unwrap(),
            },
            ..operation.clone()
        };
        assert_eq!(
            dispatch(&state, 10, officer, &altered),
            Err(refusal(R::Stale))
        );
        let mut extra = motion.clone();
        extra.recusals.push(actor(12));
        extra.recusals.sort_unstable();
        let excess = OperationV1 {
            operation: extra.digest().unwrap(),
            action: ActionV1::AcceptOffice {
                motion: frame(&extra).unwrap(),
            },
            ..operation.clone()
        };
        assert_eq!(
            dispatch(&state, 10, officer, &excess),
            Err(refusal(R::Conflict))
        );
        dispatch(&state, 10, officer, &operation).unwrap();
        assert_eq!(
            dispatch(&state, 11, officer, &operation),
            Err(refusal(R::Duplicate))
        );
        let mut row = accepted(id, officer).unwrap();
        assert_eq!(row.height, 10);
        assert_eq!(row.motion, id);
        assert_eq!(&row.account, officer);
        assert_eq!(accepted(other, officer), None);
        assert_eq!(accepted(id, &m.auditor), None);
        dispatch(&state, 11, &m.auditor, &operation).unwrap();
        let mut seen = BTreeSet::new();
        assert_eq!(
            office::restore_acceptances(
                state.view().world(),
                10,
                Some(11_000),
                &mut BTreeSet::new()
            ),
            Err(R::Evidence)
        );
        // Even an acceptance with no attempt yet must predate the authenticated tip.
        for tip in [None, Some(10_999)] {
            assert_eq!(
                office::restore_acceptances(state.view().world(), 11, tip, &mut BTreeSet::new()),
                Err(R::Evidence)
            );
        }
        office::restore_acceptances(state.view().world(), 11, Some(11_000), &mut seen).unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(summary(state.view().world(), m.facility).unwrap(), original);
        assert!(receipt(state.view().world(), id).unwrap().is_none());
        let mut block = at(&state, 12);
        let mut tx = block.transaction();
        assert_eq!(tx.world.acceptance(id, officer).unwrap(), Some(row.clone()));
        let name = seen
            .into_iter()
            .find(|k| tx.world.economic_records.get(k).unwrap() == &encode(&row).unwrap())
            .unwrap();
        row.motion = other;
        tx.world
            .economic_records
            .insert(name, encode(&row).unwrap());
        assert_eq!(
            office::restore_acceptances(
                &*tx.world,
                tx.block_height(),
                Some(tx.block_unix_timestamp_ms()),
                &mut BTreeSet::new()
            ),
            Err(R::Evidence)
        );
    }
    assert!(!ballots_bind());
    assert_eq!(
        dispatch(&state, 12, &m.appeal, &operation),
        Err(refusal(R::Unauthorized))
    );
}
