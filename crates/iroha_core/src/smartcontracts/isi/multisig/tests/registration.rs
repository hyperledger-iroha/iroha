//! Registration under the frozen baseline and under the governed successor. Under both, a
//! registration names the ID its policy commits to or is refused before it writes anything
//! (`specs/account_id_commitment.md` section 7.3); the successor adds only its TTL rule.
use super::*;
use crate::runtime::catalog::additions::MULTISIG_REGISTRATION;
use iroha_data_model::{
    account::AccountAddress,
    sns::{NameControllerV1, NameRecordV1},
};

/// A State whose root executes the frozen baseline, or the successor when `derived` holds.
fn registration_state(derived: bool) -> State {
    let world = component_world_for_multisig(World::new());
    if derived {
        crate::runtime::activate_additions_for_testing(&world, MULTISIG_REGISTRATION.module)
            .expect("activate derived multisig registration");
    }
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("multisig-derived-registration"),
    );
    assert_eq!(
        crate::runtime::multisig_registration::selected(
            state.view().world().runtime_selection.get()
        ),
        derived
    );
    state
}

/// Run `body` in one transaction of block 1.
fn in_transaction(derived: bool, body: impl FnOnce(&mut StateTransaction<'_, '_>)) {
    let state = registration_state(derived);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    body(&mut block.transaction());
}

/// Record an alias lease `owner` holds, whether or not it is registered.
fn lease_alias(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
) -> iroha_data_model::sns::NameSelectorV1 {
    let alias = AccountAlias::new(
        "victim".parse().expect("alias label"),
        None,
        DataSpaceId::UNIVERSAL,
    );
    let selector = crate::sns::selector_for_account_alias(&alias, &tx.nexus.dataspace_catalog)
        .expect("alias selector");
    let address = AccountAddress::from_account_id(owner).expect("owner address");
    let record = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    tx.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
    selector
}

fn lease_owner(
    tx: &StateTransaction<'_, '_>,
    selector: &iroha_data_model::sns::NameSelectorV1,
) -> AccountId {
    let bytes = tx
        .world
        .smart_contract_state
        .get(&crate::sns::record_storage_key(selector))
        .expect("alias lease");
    <NameRecordV1 as norito::codec::DecodeAll>::decode_all(&mut bytes.as_slice())
        .expect("canonical alias lease")
        .owner
}

/// A one-of-one specification controlled by `signatory`.
fn sole(signatory: &AccountId) -> MultisigSpec {
    spec(BTreeMap::from([(signatory.clone(), 1)]), 1)
}

fn with_ttl(mut spec: MultisigSpec, ttl_ms: u64) -> MultisigSpec {
    spec.transaction_ttl_ms = NonZeroU64::new(ttl_ms).expect("nonzero TTL");
    spec
}

fn stored_ttl(tx: &StateTransaction<'_, '_>, account: &AccountId) -> u64 {
    load_multisig_account_state_optional(tx, account)
        .expect("readable multisig state")
        .expect("multisig state")
        .transaction_ttl_ms
        .get()
}

#[test]
fn spec_identity_matches_the_registered_controller() {
    let signer = new_account_id(&checked_keypair());
    let spec = sole(&signer);
    assert_eq!(
        spec.account_id(),
        AccountId::new_multisig(spec.policy().clone())
    );
    assert_eq!(
        MultisigRegister::from_spec(None, spec.clone()).account,
        spec.account_id()
    );
}

#[test]
fn a_foreign_anchor_is_refused_under_both_selections() {
    for derived in [false, true] {
        in_transaction(derived, |tx| {
            let victim = new_account_id(&checked_keypair());
            let mallory = new_account_id(&checked_keypair());
            let selector = lease_alias(tx, &victim);
            let spec = sole(&mallory);
            let commitment = spec.account_id();
            for authority in [&mallory, &victim] {
                let error = execute_register(
                    tx,
                    authority,
                    MultisigRegister::new(victim.clone(), None, spec.clone()),
                )
                .expect_err("only the ID the policy commits to may be named");
                assert_controller_mismatch(&error);
            }
            assert_eq!(lease_owner(tx, &selector), victim);
            for absent in [&victim, &commitment] {
                assert!(tx.world.accounts.get(absent).is_none());
                assert!(tx.world.account_controller(absent).is_none());
            }
        });
    }
}

#[test]
fn a_non_member_registers_the_derived_id_without_moving_state() {
    for derived in [false, true] {
        in_transaction(derived, |tx| {
            let bystander = new_account_id(&checked_keypair());
            let selector = lease_alias(tx, &bystander);
            let first = new_account_id(&checked_keypair());
            let second = new_account_id(&checked_keypair());
            let spec = spec(BTreeMap::from([(first.clone(), 1), (second.clone(), 1)]), 2);
            let register = MultisigRegister::from_spec(None, spec.clone());
            let account = register.account.clone();
            // Registration stays open to any signer; nothing of another identity depends on it.
            execute_register(tx, &bystander, register.clone()).expect("derived registration");
            assert!(tx.world.accounts.get(&account).is_some());
            assert_eq!(
                tx.world.account_controller(&account),
                Some(&AccountController::multisig(spec.policy().clone())),
                "registration records the revealed policy"
            );
            let state = load_multisig_account_state_optional(tx, &account)
                .expect("readable multisig state")
                .expect("multisig state");
            assert_eq!(
                state,
                MultisigAccountState::new(
                    account.clone(),
                    None::<DomainId>,
                    spec.transaction_ttl_ms
                ),
            );
            // An identical replay reconciles: it writes nothing and changes nothing.
            execute_register(tx, &bystander, register).expect("an identical replay reconciles");
            assert_eq!(
                load_multisig_account_state_optional(tx, &account)
                    .expect("readable multisig state")
                    .expect("multisig state"),
                state
            );
            let role = multisig_role_for(None, &account);
            for signatory in [&first, &second] {
                assert!(
                    tx.world
                        .account_roles_iter(signatory)
                        .any(|held| held == &role),
                    "every signatory holds the role of the multisig account"
                );
            }
            assert_eq!(lease_owner(tx, &selector), bystander);
        });
    }
}

#[test]
fn derived_registration_keeps_the_controller_admission_rules() {
    in_transaction(true, |tx| {
        // A nested controller is not a policy member at all: the type admits keys only
        // (`iroha_executor_data_model` `spec_with_a_member_that_is_not_a_key_does_not_decode`).
        let signer = new_account_id(&checked_keypair());
        let secp = new_account_id(
            &KeyPair::try_from_seed(vec![7; 32], Algorithm::Secp256k1).expect("secp256k1 key"),
        );
        let register = MultisigRegister::from_spec(None, sole(&secp));
        let admitted = tx
            .crypto_admission_policy()
            .expect("crypto policy")
            .allowed_algorithms()
            .contains(&Algorithm::Secp256k1);
        assert_eq!(
            execute_register(tx, &signer, register).is_ok(),
            admitted,
            "the derived controller passes the committed signature policy"
        );
    });
}

#[test]
fn only_the_account_changes_its_ttl_under_the_successor() {
    for derived in [false, true] {
        in_transaction(derived, |tx| {
            let signer = new_account_id(&checked_keypair());
            let outsider = new_account_id(&checked_keypair());
            let spec = with_ttl(sole(&signer), 60_000);
            let register = MultisigRegister::from_spec(None, spec.clone());
            let account = register.account.clone();
            execute_register(tx, &signer, register.clone()).expect("registration");
            execute_register(tx, &outsider, register).expect("an identical replay changes nothing");
            assert_eq!(stored_ttl(tx, &account), 60_000);
            let shorter = MultisigRegister::new(account.clone(), None, with_ttl(spec.clone(), 1));
            let replay = execute_register(tx, &outsider, shorter.clone());
            if derived {
                let error = replay.expect_err("an outsider cannot change the TTL");
                assert!(
                    error.to_string().contains("different transaction TTL"),
                    "unexpected rejection: {error}"
                );
                assert_eq!(stored_ttl(tx, &account), 60_000);
                execute_register(tx, &account, shorter).expect("the account changes its own TTL");
            } else {
                replay.expect("the frozen baseline lets any signer change the TTL");
            }
            assert_eq!(stored_ttl(tx, &account), 1);
        });
    }
}

#[test]
fn executor_refuses_a_foreign_anchor_in_the_multisig_envelope_under_both_selections() {
    for derived in [false, true] {
        let signer = new_account_id(&checked_keypair());
        let anchor = new_account_id(&checked_keypair());
        let world = World::with([], [Account::new(signer.clone()).build(&signer)], []);
        if derived {
            crate::runtime::activate_additions_for_testing(&world, MULTISIG_REGISTRATION.module)
                .expect("activate derived multisig registration");
        }
        let state = runtime_state(world, ChainId::from("multisig-envelope"), None);
        let mut block = state.block(runtime_header(&state, 0));
        let mut tx = block.transaction_for_callback_testing();
        let executor = tx.world.executor.clone();
        let foreign: InstructionBox =
            MultisigRegister::new(anchor.clone(), None, sole(&signer)).into();
        let error = executor
            .execute_instruction(&mut tx, &signer, &foreign)
            .expect_err("a foreign anchor is refused under every selection");
        assert_controller_mismatch(&error);
        assert!(tx.world.accounts.get(&anchor).is_none());
        let own: InstructionBox = MultisigRegister::from_spec(None, sole(&signer)).into();
        executor
            .execute_instruction(&mut tx, &signer, &own)
            .expect("the derived identity is accepted under both selections");
    }
}
