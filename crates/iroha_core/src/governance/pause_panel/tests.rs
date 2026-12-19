//! Exact parent cut, current eligibility, restriction timing and ranked snapshot controls.
use super::*;
use crate::state::World;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Encode, Registrable,
    account::{Account, AccountIdBytes},
    governance::types::MAX_PARLIAMENT_CITIZENS_V1,
};
use iroha_model_base::state_path::StatePath;

fn citizens(n: u32) -> Vec<AccountId> {
    let mut bytes = AccountId::new(
        KeyPair::try_from_seed(vec![8; 32], Algorithm::Ed25519)
            .unwrap()
            .into_parts()
            .0,
    )
    .id_bytes()
    .to_array();
    (0..n)
        .map(|i| {
            bytes[2..6].copy_from_slice(&i.to_be_bytes());
            AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap())
        })
        .collect()
}

fn restriction(account: &AccountId, kind: &str) -> StatePath {
    format!(
        "{RESTRICTION_ROOT}{kind}{}",
        hex::encode(account.id_bytes().as_bytes())
    )
    .parse()
    .unwrap()
}

#[test]
fn pause_panel_requires_account_matching_owner_and_bond_and_both_restrictions_expired() {
    let people = citizens(3);
    let owner = &people[0];
    let absent = &people[1];
    let other = &people[2];
    let world = World::with(
        [],
        [owner, other].map(|id| Account::new(id.clone()).build(id)),
        [],
    );
    let mut block = world.block();
    let floor = Quantity::from(5_u64);
    assert!(!eligible_now(&block, owner, &floor, 8));
    for id in &people {
        block.citizens.insert(
            id.clone(),
            CitizenshipRecord::new(id.clone(), floor.clone(), 1),
        );
    }
    assert!(!eligible_now(&block, absent, &floor, 8));
    assert!(eligible_now(&block, owner, &floor, 8));
    assert!(!eligible_now(&block, owner, &6_u64.into(), 8));
    let slash = restriction(owner, SLASH);
    let suspended = restriction(owner, SUSPENSION);
    block.smart_contract_state.insert(slash, 10_u64.encode());
    assert!(!eligible_now(&block, owner, &floor, 9));
    assert!(eligible_now(&block, owner, &floor, 10));
    block
        .smart_contract_state
        .insert(suspended.clone(), 11_u64.encode());
    assert!(!eligible_now(&block, owner, &floor, 10));
    assert!(eligible_now(&block, owner, &floor, 11));
    assert!(eligible_now(&block, other, &floor, 8));
    for bytes in [vec![], vec![1; 7], vec![1; 9], 0_u64.encode()] {
        block.smart_contract_state.insert(suspended.clone(), bytes);
        assert!(!eligible_now(&block, owner, &floor, u64::MAX));
    }
    block.smart_contract_state.remove(suspended);
    block.citizens.insert(
        owner.clone(),
        CitizenshipRecord::new(other.clone(), 10_u64.into(), 1),
    );
    assert!(!eligible_now(&block, owner, &floor, u64::MAX));
}

#[test]
fn pause_panel_draw_uses_parent_through_removal_topup_restrictions_and_rollback() {
    let people = citizens(17);
    let world = World::with(
        [],
        people.iter().map(|id| Account::new(id.clone()).build(id)),
        [],
    );
    let floor = Quantity::from(5_u64);
    let suspended = restriction(&people[1], SUSPENSION);
    {
        let mut initial = world.block();
        for (i, id) in people.iter().enumerate().rev() {
            initial.citizens.insert(
                id.clone(),
                CitizenshipRecord::new(
                    id.clone(),
                    if i == 0 { 4_u64.into() } else { floor.clone() },
                    1,
                ),
            );
        }
        initial
            .smart_contract_state
            .insert(suspended.clone(), 100_u64.encode());
        initial.commit();
    }
    let draw = |block: &WorldBlock<'_>| {
        let mut seats = [None; 15];
        assert_eq!(
            parent_draw(block, &floor, 99, &[7; 32], &mut seats).unwrap(),
            Some(15)
        );
        let winners = seats.map(|id| id.unwrap().clone());
        let mut ordered = winners.clone();
        ordered.sort_unstable();
        assert_eq!(ordered.as_slice(), &people[2..]);
        winners
    };
    let mut block = world.block();
    let expected = draw(&block);
    block.accounts.remove(people[2].clone());
    block.citizens.remove(people[3].clone());
    block.citizens.insert(
        people[0].clone(),
        CitizenshipRecord::new(people[0].clone(), floor.clone(), 1),
    );
    block.smart_contract_state.remove(suspended);
    block
        .smart_contract_state
        .insert(restriction(&people[4], SLASH), 150_u64.encode());
    assert!(eligible_now(&block, &people[0], &floor, 99));
    assert!(eligible_now(&block, &people[1], &floor, 99));
    for person in &people[2..5] {
        assert!(!eligible_now(&block, person, &floor, 99));
    }
    assert_eq!(draw(&block), expected);
    drop(block);
    let retry = world.block();
    assert_eq!(draw(&retry), expected);
    assert!(!eligible_now(&retry, &people[1], &floor, 99));
    assert!(eligible_now(&retry, &people[1], &floor, 100));
}

#[test]
fn pause_panel_top_prefix_matches_full_governance_score_order_at_each_panel_size() {
    use iroha_crypto::blake2::{Blake2b512, Digest as _};
    let people = citizens(73);
    for seed in [[3_u8; 32], [5; 32]] {
        let mut ranked: Vec<_> = people
            .iter()
            .map(|id| {
                let mut hash = Blake2b512::new();
                hash.update(b"iroha:beacon-sortition:v1:sccp:pause-panel|");
                hash.update(seed);
                hash.update(id.encode());
                let score: [u8; 32] = hash.finalize()[..32].try_into().unwrap();
                (std::cmp::Reverse(score), id)
            })
            .collect();
        ranked.sort_unstable();
        for k in [5, 7, 9] {
            for n in [0, 2 * k - 1, 2 * k, 3 * k - 1, 3 * k, people.len()] {
                let mut seats = [None; 27];
                let count = super::super::draw::pause_panel_ranking(
                    &seed,
                    people[..n].iter(),
                    &mut seats[..3 * k],
                )
                .unwrap()
                .unwrap();
                assert_eq!(count, n.min(3 * k));
                let expected: Vec<_> = ranked
                    .iter()
                    .filter(|(_, id)| people[..n].contains(id))
                    .take(count)
                    .map(|(_, id)| Some(*id))
                    .collect();
                assert_eq!(&seats[..count], expected.as_slice());
                assert!(seats[count..].iter().all(Option::is_none));
            }
        }
    }
}

#[test]
fn pause_panel_encoding_refusal_discards_the_output_and_retries_at_the_same_cut() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};
    let people = citizens(20);
    let seed = [17; 32];
    use super::super::draw::pause_panel_ranking;
    let mut seats = [Some(&people[0]); 15];
    let mut refused = false;
    let result = with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: 64,
        },
        || {
            refused = pause_panel_ranking(&seed, people.iter(), &mut seats).is_err();
            Ok(())
        },
    );
    assert!(refused && result.is_err());
    assert_eq!(seats, [None; 15]);
    assert_eq!(
        pause_panel_ranking(&seed, people.iter(), &mut seats).unwrap(),
        Some(15)
    );
    let mut fresh = [None; 15];
    assert_eq!(
        pause_panel_ranking(&seed, people.iter(), &mut fresh).unwrap(),
        Some(15)
    );
    assert_eq!(seats, fresh);
}

#[test]
fn pause_panel_snapshot_at_citizen_limit_and_overflow_never_returns_partial_draw() {
    let people = citizens(MAX_PARLIAMENT_CITIZENS_V1 + 1);
    let mut seats = [None; 27];
    let n = people.len() - 1;
    assert_eq!(
        super::super::draw::pause_panel_ranking(&[17; 32], people[..n].iter(), &mut seats).unwrap(),
        Some(27)
    );
    let distinct: std::collections::BTreeSet<_> = seats.iter().flatten().collect();
    assert_eq!(distinct.len(), 27);
    assert_eq!(
        super::super::draw::pause_panel_ranking(&[17; 32], people.iter(), &mut seats).unwrap(),
        None
    );
    assert_eq!(seats, [None; 27]);
    let mut oversized = [Some(&people[0]); 28];
    assert_eq!(
        super::super::draw::pause_panel_ranking(&[17; 32], people.iter(), &mut oversized).unwrap(),
        None
    );
    assert_eq!(oversized, [None; 28]);
}
