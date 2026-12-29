#[test]
fn replace_account_controller_single_to_multisig_materializes_members_and_preserves_alias() {
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("replace", "universal").unwrap();
    let owner_key = checked_keypair();
    let owner_id = new_account_id(&owner_key);
    let mut world = World::new();
    seed_domain_name_lease(&mut world, &owner_id, &domain_id);
    let state = multisig_state(world, "replace-single-to-multisig");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "domain registration",
    );
    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &owner_id,
        "register single-key account",
    );
    let alias = bind_account_label(
        &mut state_transaction,
        &owner_id,
        &owner_id,
        &domain_id,
        "treasury",
    );

    let member1 = checked_keypair();
    let member2 = checked_keypair();
    let policy = multisig_policy_for_members(&[(&member1, 1), (&member2, 1)]);

    let updated_account = replace_account_controller(
        &owner_id,
        &mut state_transaction,
        &owner_id,
        AccountController::multisig(policy),
    )
    .expect("replace single-key controller with multisig");

    assert!(
        multisig_spec(&state_transaction, &updated_account).is_ok(),
        "multisig replacement should persist native multisig state"
    );
    assert!(
        state_transaction
            .world
            .account(&AccountId::new(member1.public_key().clone()))
            .is_ok(),
        "first signatory account should be materialized"
    );
    assert!(
        state_transaction
            .world
            .account(&AccountId::new(member2.public_key().clone()))
            .is_ok(),
        "second signatory account should be materialized"
    );
    assert_eq!(
        state_transaction.world.account_aliases.get(&alias),
        Some(&updated_account)
    );
    assert_eq!(
        state_transaction
            .world
            .account_rekey_records
            .get(&alias)
            .expect("rekey record should remain")
            .active_account_id,
        updated_account
    );
}

#[test]
fn replace_account_controller_multisig_to_single_clears_memberships() {
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("single", "universal").unwrap();
    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let mut world = World::new();
    seed_domain_name_lease(&mut world, &signer1_id, &domain_id);
    let state = multisig_state(world, "replace-multisig-to-single");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::Plain,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
        ],
    );

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );
    let alias = bind_account_label(
        &mut state_transaction,
        &signer1_id,
        &multisig_id,
        &domain_id,
        "payments",
    );

    let replacement_key = checked_keypair();
    let replacement_account = AccountId::new(replacement_key.public_key().clone());
    let updated_account = replace_account_controller(
        &signer1_id,
        &mut state_transaction,
        &multisig_id,
        AccountController::single(replacement_key.public_key().clone()),
    )
    .expect("replace multisig controller with single-key");

    assert_eq!(updated_account, replacement_account);
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer1_id),
        BTreeSet::new()
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer2_id),
        BTreeSet::new()
    );
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_account_state_key(&updated_account))
            .is_none(),
        "single-key replacement should clear native multisig state"
    );
    assert_eq!(
        state_transaction.world.account_aliases.get(&alias),
        Some(&updated_account)
    );
}

#[test]
fn replace_account_controller_multisig_to_multisig_repoints_memberships() {
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("repoint", "universal").unwrap();
    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer3 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let signer3_id = new_account_id(&signer3);
    let mut world = World::new();
    seed_domain_name_lease(&mut world, &signer1_id, &domain_id);
    let state = multisig_state(world, "replace-multisig-to-multisig");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::Plain,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
            (&signer3_id, "register signer3"),
        ],
    );

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    let replacement_policy = multisig_policy_for_members(&[(&signer2, 1), (&signer3, 1)]);
    let updated_account = replace_account_controller(
        &signer1_id,
        &mut state_transaction,
        &multisig_id,
        AccountController::multisig(replacement_policy),
    )
    .expect("replace multisig controller with new multisig policy");

    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer1_id),
        BTreeSet::new()
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer2_id),
        BTreeSet::from([updated_account.clone()])
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer3_id),
        BTreeSet::from([updated_account.clone()])
    );

    let updated_spec = multisig_spec(&state_transaction, &updated_account)
        .expect("updated multisig spec should be available");
    assert_eq!(
        updated_spec
            .signatories
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([signer2_id, signer3_id])
    );
}
