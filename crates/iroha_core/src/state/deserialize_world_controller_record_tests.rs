//! Snapshot restore of controller records (`specs/account_id_commitment.md` section 7.1,
//! review F6): a record round-trips, and a record that does not bind its account ID refuses
//! the restore. The stored policy bound (R3 t4): the record write re-checks it, and a record
//! over it fails the restore at decode. The testing record write gives what the production
//! write gives.

use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::{AccountController, AccountId};

fn restore(world: &World) -> Result<World, String> {
    restore_json(&json::to_json(world).unwrap())
}

fn restore_json(encoded: &str) -> Result<World, String> {
    let ivm = IVM::new(0);
    let seed = IvmSeed {
        ivm: &ivm,
        _marker: PhantomData,
    };
    parse_world(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        SnapshotJsonMap::parse(encoded, "world").map_err(|error| error.to_string())?,
        &seed,
    )
    .map_err(crate::state::deserialize::snapshot_format_error_for_test)
    .map_err(|error| error.to_string())
}

/// A world holding the single controller `controller` as the record of `id`.
fn world_with_record(id: &AccountId, controller: AccountController) -> World {
    let world = World::default();
    let mut block = world.block();
    block.account_controllers.insert(id.clone(), controller);
    block.commit();
    world
}

#[test]
fn a_bound_record_round_trips_and_an_unbound_one_refuses_the_restore() {
    let key = KeyPair::from_seed(vec![0x73; 32], Algorithm::Ed25519);
    let id = AccountId::new(key.public_key().clone());
    let controller = AccountController::single(key.public_key().clone());
    let restored = restore(&world_with_record(&id, controller.clone())).expect("restore");
    assert_eq!(
        restored.account_controllers.view().get(&id),
        Some(&controller)
    );
    let other = KeyPair::from_seed(vec![0x74; 32], Algorithm::Ed25519);
    let Err(error) = restore(&world_with_record(
        &id,
        AccountController::single(other.public_key().clone()),
    )) else {
        panic!("an unbound record must refuse the restore");
    };
    assert!(error.contains("account_controllers"), "{error}");
    assert!(error.contains("does not bind"), "{error}");
}

/// Every `members` array in `value`, extended with `extra` copies of its first member.
fn grow_members(value: &mut norito::json::Value, extra: usize) -> usize {
    match value {
        norito::json::Value::Object(map) => {
            let mut grown = 0;
            for (key, field) in map.iter_mut() {
                if key == "members"
                    && let norito::json::Value::Array(members) = field
                {
                    let first = members[0].clone();
                    members.extend(core::iter::repeat_n(first, extra));
                    grown += 1;
                } else {
                    grown += grow_members(field, extra);
                }
            }
            grown
        }
        norito::json::Value::Array(items) => {
            items.iter_mut().map(|item| grow_members(item, extra)).sum()
        }
        _ => 0,
    }
}

#[test]
fn an_over_bound_record_is_refused_at_the_write_and_fails_the_restore_at_decode() {
    use iroha_data_model::{
        account::{MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigMember, MultisigPolicy},
        isi::error::AccountAdmissionError,
    };
    let too_large = iroha_data_model::account::MultisigPolicyError::PolicyTooLarge {
        encoded_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1,
        max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
    }
    .to_string();
    // The write's rule. No over-bound policy value can be built outside the data
    // model (every construction and decode refuses it), so the rule is checked on
    // its length; the write applies it to `canonical_encoded_len`.
    assert_eq!(
        crate::state::policy_within_record_bound(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1),
        Ok(())
    );
    assert_eq!(
        crate::state::policy_within_record_bound(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1),
        Err(AccountAdmissionError::InvalidAccountController(too_large))
    );

    let members = [0x75_u8, 0x76]
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            MultisigMember::new(key.public_key().clone(), 1).expect("member")
        })
        .to_vec();
    let policy = MultisigPolicy::new(1, members).expect("policy");
    let id = AccountId::new_multisig(policy.clone());
    let controller = AccountController::Multisig(policy);
    let world = world_with_record(&id, controller.clone());
    let mut value: norito::json::Value =
        norito::json::from_str(&json::to_json(&world).unwrap()).unwrap();
    // A record of 2 + 3,400 Ed25519 members is past the bound (79 bytes each).
    assert!(grow_members(&mut value, 3_400) >= 1);
    let error = restore_json(&norito::json::to_json(&value).unwrap())
        .err()
        .expect("an over-bound record refuses the restore");
    assert!(
        error.contains(&format!(
            "over the {MULTISIG_POLICY_MAX_ENCODED_BYTES_V1}-byte bound"
        )),
        "{error}"
    );
    // The same record within the bound restores.
    let restored = restore(&world).expect("restore");
    assert_eq!(
        restored.account_controllers.view().get(&id),
        Some(&controller)
    );
}

/// The testing record write is the production one (coordinator ruling of 2026-12-12 on
/// `World::insert_account_controller_for_testing`): for the same inputs, in the same order,
/// it returns what `record_account_controller` returns inside an executing transaction, and
/// it leaves the same record.
///
/// No over-bound policy value can be built outside the data model; here the constructor
/// refuses the 51st ML-DSA-87 member. The bound is therefore checked at its edge: both writes
/// take the 50-member ML-DSA-87 policy (260,066 bytes), and the write's rule refuses one byte
/// more.
#[test]
fn the_testing_record_write_refuses_and_admits_as_the_production_write_does() {
    use crate::state::WorldReadOnly as _;
    use iroha_data_model::{
        account::{
            MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigMember, MultisigPolicy,
            MultisigPolicyError,
        },
        isi::error::AccountAdmissionError,
    };
    let keys: Vec<KeyPair> = (0..51_u64)
        .map(|index| {
            let mut seed = vec![0x77; 32];
            seed[..8].copy_from_slice(&index.to_le_bytes());
            KeyPair::from_seed(seed, Algorithm::MlDsa87)
        })
        .collect();
    let members = |count: usize| -> Vec<MultisigMember> {
        keys[..count]
            .iter()
            .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
            .collect()
    };
    assert!(
        matches!(
            MultisigPolicy::new(1, members(51)),
            Err(MultisigPolicyError::PolicyTooLarge {
                max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
                ..
            })
        ),
        "no over-bound policy value exists to write"
    );
    assert!(
        crate::state::policy_within_record_bound(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1).is_err()
    );
    let at_bound = MultisigPolicy::new(1, members(50)).expect("the largest ML-DSA-87 policy");
    assert!(at_bound.canonical_encoded_len() <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    let small = MultisigPolicy::new(1, members(2)).expect("a small policy");
    let at_bound_id = AccountId::new_multisig(at_bound.clone());
    let small_id = AccountId::new_multisig(small.clone());
    let at_bound_record = AccountController::Multisig(at_bound);
    let small_record = AccountController::Multisig(small);
    // In order: the at-bound record is added; writing it again changes nothing; a controller
    // that does not bind the ID is refused either way round.
    let cases = [
        (&at_bound_id, &at_bound_record, Ok(true)),
        (&at_bound_id, &at_bound_record, Ok(false)),
        (
            &small_id,
            &at_bound_record,
            Err(AccountAdmissionError::AccountControllerMismatch),
        ),
        (
            &at_bound_id,
            &small_record,
            Err(AccountAdmissionError::AccountControllerMismatch),
        ),
    ];

    let mut testing = World::new();
    let state = crate::state::State::new_for_testing(
        World::new(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let mut block = state.block(iroha_data_model::block::BlockHeader::new(
        core::num::NonZeroU64::new(1).expect("height"),
        None,
        None,
        0,
        0,
    ));
    let mut production = block.transaction();
    for (id, controller, expected) in cases {
        let by_testing = testing.insert_account_controller_for_testing(id, controller);
        let by_production = production.world.record_account_controller(id, controller);
        assert_eq!(by_testing, by_production, "{expected:?}");
        assert_eq!(by_testing, expected);
    }
    for id in [&at_bound_id, &small_id] {
        assert_eq!(
            testing.view().account_controller(id),
            production.world.account_controller(id)
        );
    }
    assert_eq!(
        testing.view().account_controller(&at_bound_id),
        Some(&at_bound_record)
    );
}
