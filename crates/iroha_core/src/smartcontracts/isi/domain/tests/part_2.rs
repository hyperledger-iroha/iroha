#[test]
fn set_account_label_binds_existing_multisig_account_with_rekey_record() {
    let (state, domain_id, authority) = alias_test_state();

    let member_a =
        MultisigMember::new(checked_keypair().public_key().clone(), 1).expect("multisig member");
    let member_b =
        MultisigMember::new(checked_keypair().public_key().clone(), 1).expect("multisig member");
    let policy = MultisigPolicy::new(2, vec![member_a, member_b]).expect("multisig policy");
    let account_id = AccountId::new_multisig(policy);
    let account_label = alias_in_domain(&domain_id, "cbdc".parse::<Name>().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register unlabeled multisig account");
    seed_account_alias_lease(&mut tx, &account_id, &account_label);

    CasTestPrimaryAccountAlias {
        account: account_id.clone(),
        alias: Some(account_label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind label to existing multisig account");

    assert_eq!(
        tx.world.account_aliases.get(&account_label),
        Some(&account_id),
        "multisig alias index should be inserted"
    );
    let rekey_record = tx
        .world
        .account_rekey_records
        .get(&account_label)
        .expect("multisig aliases should create rekey records");
    assert_eq!(
        rekey_record.active_account_id, account_id,
        "rekey record should point at the multisig account"
    );
    assert!(
        rekey_record.active_signatory.is_none(),
        "multisig rekey records should not invent a single-key signatory"
    );
    assert_eq!(
        tx.world
            .account(&account_id)
            .expect("account should exist")
            .label(),
        Some(&account_label),
        "multisig account should expose the bound label"
    );
}

#[test]
fn account_rekey_upsert_records_alias_reassignment_provenance() {
    let state = test_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let alias = AccountAlias::domainless(
        "direct-reassignment".parse().expect("alias label"),
        DataSpaceId::UNIVERSAL,
    );
    let first = fresh_account_id();
    let second = fresh_account_id();

    upsert_account_rekey_record(&mut tx, &alias, &first).expect("initial continuity record");
    upsert_account_rekey_record(&mut tx, &alias, &second).expect("alias reassignment");
    let record = tx
        .world
        .account_rekey_records
        .get(&alias)
        .expect("updated continuity record");
    assert_eq!(record.active_account_id, second);
    assert_eq!(record.previous_account_ids, vec![first]);
    assert_eq!(
        record.transition_provenance,
        vec![AccountRekeyTransitionProvenance::AliasReassignment]
    );
    let active_account_id = record.active_account_id.clone();

    let mismatched_alias = AccountAlias::domainless(
        "mismatched".parse().expect("alias label"),
        DataSpaceId::UNIVERSAL,
    );
    tx.world.account_rekey_records.insert(
        alias.clone(),
        AccountRekeyRecord::new(mismatched_alias, active_account_id),
    );
    let replacement = fresh_account_id();
    let error = upsert_account_rekey_record(&mut tx, &alias, &replacement)
        .expect_err("mismatched embedded alias must fail closed");
    assert!(error.to_string().contains("mismatched continuity record"));
}

#[derive(Clone, Copy)]
enum AliasBindingOperation {
    PrimaryLabel,
    AdditionalAlias,
}

#[derive(Clone, Copy)]
enum RegistrarPermissionScope {
    Domain,
    Global,
}

fn assert_registrar_cannot_repoint_existing_alias(
    operation: AliasBindingOperation,
    permission_scope: RegistrarPermissionScope,
) {
    let mut state = test_state();
    let domain_id = DomainId::try_new("label", "universal").expect("domain id");
    let domain_owner = (*ALICE_ID).clone();
    let registrar = (*BOB_ID).clone();
    seed_domain(&mut state, &domain_id, &domain_owner);
    seed_account(&mut state, &registrar, &domain_id);

    let alias_name = match permission_scope {
        RegistrarPermissionScope::Domain => "banking",
        RegistrarPermissionScope::Global => "issuance",
    };
    let alias = alias_in_domain(&domain_id, alias_name.parse::<Name>().expect("alias name"));
    let first_id = fresh_account_id();
    let second_id = fresh_account_id();
    let permission = match permission_scope {
        RegistrarPermissionScope::Domain => CanRegisterAccount {
            domain: domain_id.clone(),
        }
        .into(),
        RegistrarPermissionScope::Global => Permission::new(
            "CanRegisterAccount".parse().expect("permission name"),
            iroha_primitives::json::Json::new(()),
        ),
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Grant::account_permission(permission, registrar.clone())
        .execute(&domain_owner, &mut tx)
        .expect("grant registrar permission");
    seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id);
    seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias);
    for account_id in [&first_id, &second_id] {
        Register::account(Account::new(account_id.clone()))
            .execute(&domain_owner, &mut tx)
            .expect("register alias fixture account");
    }
    seed_account_alias_lease(&mut tx, &first_id, &alias);

    match operation {
        AliasBindingOperation::PrimaryLabel => CasTestPrimaryAccountAlias {
            account: first_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&domain_owner, &mut tx)
        .expect("seed primary alias on first account"),
        AliasBindingOperation::AdditionalAlias => EnsureTestAccountAliasBinding {
            account: first_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&domain_owner, &mut tx)
        .expect("bind additional alias to first account"),
    }

    seed_account_alias_lease(&mut tx, &second_id, &alias);
    let error = match operation {
        AliasBindingOperation::PrimaryLabel => CasTestPrimaryAccountAlias {
            account: second_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&registrar, &mut tx)
        .expect_err("registrar must use an explicit CAS rebind operation"),
        AliasBindingOperation::AdditionalAlias => EnsureTestAccountAliasBinding {
            account: second_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&registrar, &mut tx)
        .expect_err("registrar must not repoint an existing alias"),
    };
    assert!(
        instruction_error_contains(&error, "alias.binding.conflict"),
        "unexpected error: {error}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&alias),
        Some(&first_id),
        "conflicting setup must preserve the existing binding"
    );

    match operation {
        AliasBindingOperation::PrimaryLabel => {
            assert_eq!(
                tx.world
                    .account(&first_id)
                    .expect("first account should exist")
                    .label(),
                Some(&alias),
                "conflicting setup must preserve the existing primary alias"
            );
            if matches!(permission_scope, RegistrarPermissionScope::Domain) {
                assert_eq!(
                    tx.world
                        .account(&second_id)
                        .expect("second account should exist")
                        .label(),
                    None,
                    "conflicting setup must not modify the requested target"
                );
                let rekey_record = tx
                    .world
                    .account_rekey_records
                    .get(&alias)
                    .expect("existing binding should retain its continuity record");
                assert_eq!(rekey_record.active_account_id, first_id);
                assert!(rekey_record.previous_account_ids.is_empty());
                assert!(rekey_record.transition_provenance.is_empty());
                assert_eq!(
                    rekey_record.active_signatory,
                    first_id.try_signatory().cloned(),
                    "rekey record must retain the existing controller"
                );
            }
        }
        AliasBindingOperation::AdditionalAlias => assert_eq!(
            tx.world
                .account(&first_id)
                .expect("first account should exist")
                .label(),
            None,
            "an additional alias conflict must not alter primary state"
        ),
    }
}

#[test]
fn set_account_label_rejects_account_registrar_repointing_existing_alias() {
    assert_registrar_cannot_repoint_existing_alias(
        AliasBindingOperation::PrimaryLabel,
        RegistrarPermissionScope::Domain,
    );
}

#[test]
fn set_account_label_rejects_global_registrar_repointing_existing_alias() {
    assert_registrar_cannot_repoint_existing_alias(
        AliasBindingOperation::PrimaryLabel,
        RegistrarPermissionScope::Global,
    );
}

#[test]
fn bind_account_alias_adds_multiple_aliases_to_existing_multisig_account() {
    let (state, domain_id, authority) = alias_test_state();

    let member_a =
        MultisigMember::new(checked_keypair().public_key().clone(), 1).expect("multisig member");
    let member_b =
        MultisigMember::new(checked_keypair().public_key().clone(), 1).expect("multisig member");
    let policy = MultisigPolicy::new(2, vec![member_a, member_b]).expect("multisig policy");
    let account_id = AccountId::new_multisig(policy);
    let banking_label = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap());
    let issuance_label = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register unlabeled multisig account");
    seed_account_alias_lease(&mut tx, &account_id, &banking_label);
    seed_account_alias_lease(&mut tx, &account_id, &issuance_label);

    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(banking_label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind banking alias");
    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(issuance_label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind issuance alias");

    assert_eq!(
        tx.world.account_aliases.get(&banking_label),
        Some(&account_id),
        "banking alias should resolve to the multisig account"
    );
    assert_eq!(
        tx.world.account_aliases.get(&issuance_label),
        Some(&account_id),
        "issuance alias should resolve to the same multisig account"
    );
    let banking_record = tx
        .world
        .account_rekey_records
        .get(&banking_label)
        .expect("banking alias should create a rekey record");
    assert_eq!(
        banking_record.active_account_id, account_id,
        "banking rekey record should resolve to the multisig account"
    );
    assert!(
        banking_record.active_signatory.is_none(),
        "multisig alias records should not expose a single-key signatory"
    );
    let issuance_record = tx
        .world
        .account_rekey_records
        .get(&issuance_label)
        .expect("issuance alias should create a rekey record");
    assert_eq!(
        issuance_record.active_account_id, account_id,
        "issuance rekey record should resolve to the multisig account"
    );
    assert!(
        issuance_record.active_signatory.is_none(),
        "multisig alias records should not expose a single-key signatory"
    );
    assert!(
        tx.world
            .account(&account_id)
            .expect("account should exist")
            .label()
            .is_none(),
        "binding extra aliases should not overwrite the account's canonical label"
    );
}

#[test]
fn unregister_account_removes_all_bound_aliases() {
    let (state, domain_id, authority) = alias_test_state();

    let primary_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let bound_label =
        AccountAlias::domainless("public".parse::<Name>().unwrap(), DataSpaceId::UNIVERSAL);
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease_record(&mut tx, &account_id, &primary_label);
    seed_account_alias_lease_record(&mut tx, &account_id, &bound_label);
    Register::account(Account::new(account_id.clone()).with_label(Some(primary_label.clone())))
        .execute(&authority, &mut tx)
        .expect("register account with primary label");
    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(bound_label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind additional alias");

    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister account");

    assert!(tx.world.account_aliases.get(&primary_label).is_none());
    assert!(tx.world.account_aliases.get(&bound_label).is_none());
    assert!(tx.world.account_rekey_records.get(&primary_label).is_none());
    assert!(tx.world.account_rekey_records.get(&bound_label).is_none());
    assert!(
        tx.world
            .account_aliases_by_account
            .get(&account_id)
            .is_none(),
        "reverse alias index must be cleared on unregister"
    );
}

#[test]
fn broad_account_alias_binding_clear_is_rejected_without_mutation() {
    let (state, domain_id, authority) = alias_test_state();

    let primary_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let root_alias =
        AccountAlias::domainless("public".parse::<Name>().unwrap(), DataSpaceId::UNIVERSAL);
    let domain_alias = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap());
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease_record(&mut tx, &account_id, &primary_label);
    seed_account_alias_lease_record(&mut tx, &account_id, &root_alias);
    seed_account_alias_lease_record(&mut tx, &account_id, &domain_alias);
    Register::account(Account::new(account_id.clone()).with_label(Some(primary_label.clone())))
        .execute(&authority, &mut tx)
        .expect("register account with primary label");
    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(root_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind root alias");
    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(domain_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind domain alias");

    let error = EnsureTestAccountAliasBinding::clear(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("broad secondary-alias clearing is not a lifecycle CAS operation");
    assert!(instruction_error_contains(
        &error,
        "broad alias clearing was removed"
    ));

    assert_eq!(
        tx.world.account_aliases.get(&primary_label),
        Some(&account_id),
        "primary alias binding must remain"
    );
    assert_eq!(tx.world.account_aliases.get(&root_alias), Some(&account_id));
    assert_eq!(
        tx.world.account_aliases.get(&domain_alias),
        Some(&account_id)
    );
    assert!(tx.world.account_rekey_records.get(&root_alias).is_some());
    assert!(tx.world.account_rekey_records.get(&domain_alias).is_some());
    assert_eq!(
        tx.world
            .account(&account_id)
            .expect("account should exist")
            .label(),
        Some(&primary_label),
        "clear must not remove the primary alias"
    );
    let remaining_aliases = tx
        .world
        .account_aliases_by_account
        .get(&account_id)
        .expect("reverse index should remain intact");
    assert_eq!(remaining_aliases.len(), 3);
    assert!(remaining_aliases.contains(&primary_label));
    assert!(remaining_aliases.contains(&root_alias));
    assert!(remaining_aliases.contains(&domain_alias));
}

#[test]
fn alias_setup_rejects_stale_non_empty_binding() {
    let (state, domain_id, authority) = alias_domain_state();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (alias, stale_owner, account_id) =
        seed_stale_alias_fixture(&mut tx, &authority, &domain_id, "banking");

    let error = EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("declarative setup must reject stale non-empty binding drift");
    assert!(instruction_error_contains(&error, "alias.binding.conflict"));

    assert_stale_alias_preserved(&tx, &alias, &stale_owner);
}

#[derive(Clone, Copy)]
enum AccountRegistrarScope {
    Domain,
    Global,
}

fn assert_account_registrar_can_bind_alias(scope: AccountRegistrarScope) {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id");
    let domain_owner = (*ALICE_ID).clone();
    let registrar = (*BOB_ID).clone();
    seed_domain(&mut state, &domain_id, &domain_owner);
    seed_account(&mut state, &registrar, &domain_id);

    let (alias_name, permission, grant_expectation, bind_expectation) = match scope {
        AccountRegistrarScope::Domain => (
            "banking",
            Permission::from(CanRegisterAccount {
                domain: domain_id.clone(),
            }),
            "grant registrar permission",
            "registrar should bind alias",
        ),
        AccountRegistrarScope::Global => (
            "issuance",
            Permission::new(
                "CanRegisterAccount".parse().expect("permission name"),
                iroha_primitives::json::Json::new(()),
            ),
            "grant global registrar permission",
            "global registrar should bind alias",
        ),
    };
    let alias = alias_in_domain(&domain_id, alias_name.parse::<Name>().unwrap());
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Grant::account_permission(permission, registrar.clone())
        .execute(&domain_owner, &mut tx)
        .expect(grant_expectation);
    seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&domain_owner, &mut tx)
        .expect("register account");
    seed_account_alias_lease(&mut tx, &account_id, &alias);

    EnsureTestAccountAliasBinding {
        account: account_id.clone(),
        alias: Some(alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&registrar, &mut tx)
    .expect(bind_expectation);

    assert_eq!(
        tx.world.account_aliases.get(&alias),
        Some(&account_id),
        "registrar-bound alias should resolve to the target account"
    );
}

#[test]
fn bind_account_alias_allows_account_registrar_for_domain() {
    assert_account_registrar_can_bind_alias(AccountRegistrarScope::Domain);
}

#[test]
fn bind_account_alias_allows_global_account_registrar() {
    assert_account_registrar_can_bind_alias(AccountRegistrarScope::Global);
}

#[test]
fn bind_account_alias_rejects_alias_owned_by_different_account_without_registrar_rights() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id");
    let domain_owner = (*ALICE_ID).clone();
    let unauthorized = (*BOB_ID).clone();
    seed_domain(&mut state, &domain_id, &domain_owner);
    seed_account(&mut state, &unauthorized, &domain_id);

    let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap());
    let first_id = fresh_account_id();
    let second_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias);
    Register::account(Account::new(first_id.clone()))
        .execute(&domain_owner, &mut tx)
        .expect("register first account");
    Register::account(Account::new(second_id.clone()))
        .execute(&domain_owner, &mut tx)
        .expect("register second account");
    seed_account_alias_lease(&mut tx, &first_id, &alias);

    EnsureTestAccountAliasBinding {
        account: first_id.clone(),
        alias: Some(alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&domain_owner, &mut tx)
    .expect("bind alias to first account");

    let err = EnsureTestAccountAliasBinding {
        account: second_id.clone(),
        alias: Some(alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&unauthorized, &mut tx)
    .expect_err("alias collision should be rejected");

    assert!(
        instruction_error_contains(&err, "alias.owner.conflict"),
        "error should preserve the existing lease-owner conflict: {err}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&alias),
        Some(&first_id),
        "existing alias binding must remain unchanged"
    );
}

#[test]
fn bind_account_alias_rejects_account_registrar_repointing_existing_alias() {
    assert_registrar_cannot_repoint_existing_alias(
        AliasBindingOperation::AdditionalAlias,
        RegistrarPermissionScope::Domain,
    );
}

#[test]
fn bind_account_alias_rejects_global_registrar_repointing_existing_alias() {
    assert_registrar_cannot_repoint_existing_alias(
        AliasBindingOperation::AdditionalAlias,
        RegistrarPermissionScope::Global,
    );
}

#[test]
fn register_account_rejects_phone_like_label() {
    let (state, domain_id, authority) = alias_domain_state();

    let account_label = alias_in_domain(&domain_id, "+819398553445".parse::<Name>().unwrap());
    let account_id = fresh_account_id();
    let new_account = Account::new(account_id.clone()).with_label(Some(account_label));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let err = Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect_err("phone-like label should be rejected");
    assert!(
        err.to_string().contains("raw PII"),
        "error should mention raw PII: {err}"
    );
}

#[test]
fn transfer_domain_rejects_authority_without_ownership() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let transferred_domain_id: DomainId =
        DomainId::try_new("foo", "universal").expect("foo domain id");
    let user1 = fresh_account_id();
    let user2 = fresh_account_id();

    let authority_domain: DomainId =
        DomainId::try_new("wonderland", "universal").expect("domain id");
    seed_domain(&mut state, &authority_domain, &authority);
    seed_account(&mut state, &authority, &authority_domain);
    seed_domain(&mut state, &users_domain_id, &user1);
    seed_domain(&mut state, &transferred_domain_id, &user1);
    seed_account(&mut state, &user1, &users_domain_id);
    seed_account(&mut state, &user2, &users_domain_id);

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let err = Transfer::domain(user1.clone(), transferred_domain_id.clone(), user2)
        .execute(&authority, &mut tx)
        .expect_err("transfer must fail for authority that does not own source or domain");
    assert!(
        err.to_string()
            .contains("Can't transfer domain of another account"),
        "unexpected transfer error: {err}"
    );
    assert_eq!(
        tx.world
            .domain(&transferred_domain_id)
            .expect("domain should still exist")
            .owned_by(),
        &user1
    );
}

#[test]
fn register_account_rejects_opaque_ids_without_uaid() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("opaque", "world").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let account_id = fresh_account_id();
    let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::missing-uaid"));
    let new_account = NewAccount {
        id: account_id,
        metadata: Metadata::default(),
        label: None,
        uaid: None,
        opaque_ids: vec![opaque],
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let err = Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect_err("opaque ids without UAID should be rejected");
    assert!(
        err.to_string()
            .contains("Opaque identifiers require a UAID"),
        "unexpected error: {err}"
    );
}

#[test]
fn register_account_rejects_duplicate_opaque_ids() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("opaque", "dupes").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let account_id = fresh_account_id();
    let uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-dupes"));
    let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::dupe"));
    let new_account = NewAccount {
        id: account_id,
        metadata: Metadata::default(),
        label: None,
        uaid: Some(uaid),
        opaque_ids: vec![opaque, opaque],
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let err = Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect_err("duplicate opaque ids should be rejected");
    assert!(
        err.to_string().contains("duplicate opaque identifier"),
        "unexpected error: {err}"
    );
}

#[test]
fn register_account_rejects_opaque_id_collisions() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("opaque", "collide").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::collide"));
    let first_id = fresh_account_id();
    let second_id = fresh_account_id();
    let first_uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-collide-1"));
    let second_uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-collide-2"));

    let first_account = NewAccount {
        id: first_id.clone(),
        metadata: Metadata::default(),
        label: None,
        uaid: Some(first_uaid),
        opaque_ids: vec![opaque],
    };
    let second_account = NewAccount {
        id: second_id.clone(),
        metadata: Metadata::default(),
        label: None,
        uaid: Some(second_uaid),
        opaque_ids: vec![opaque],
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(first_account)
        .execute(&authority, &mut tx)
        .expect("register first account");

    let err = Register::account(second_account)
        .execute(&authority, &mut tx)
        .expect_err("opaque id collisions should be rejected");
    assert!(
        err.to_string().contains("already bound to UAID"),
        "unexpected error: {err}"
    );
    assert_eq!(
        tx.world.opaque_uaids.get(&opaque),
        Some(&first_uaid),
        "opaque id should remain bound to first UAID"
    );
    assert!(
        tx.world.accounts.get(&second_id).is_none(),
        "colliding account must not be inserted"
    );
}

#[test]
fn register_account_rejects_disallowed_algorithms() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("disallowed", "curves").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);
    allow_only_ed25519(&mut state);

    let secp_pair = checked_keypair_with_algorithm(Algorithm::Secp256k1);
    let account_id = AccountId::new(secp_pair.public_key().clone());
    let new_account = Account::new(account_id.clone());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let err = Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect_err("registration with disallowed algorithm must fail");
    let err_string = err.to_string();
    assert!(
        err_string.contains("crypto.allowed_signing"),
        "error should reference allowed_signing gating: {err_string}"
    );
}

#[cfg(feature = "bls")]
#[test]
fn register_account_allows_bls_even_when_not_in_allowed_signing() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("bls", "allowed").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    allow_only_ed25519(&mut state);

    let bls_pair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let account_id = AccountId::new(bls_pair.public_key().clone());
    let new_account = Account::new(account_id.clone());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("BLS controllers should be allowed for consensus accounts");
}

#[test]
fn register_account_rejects_disallowed_curve_ids() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("restricted", "curves").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    {
        let mut guard = state.crypto.write();
        let mut cfg = (**guard).clone();
        cfg.allowed_curve_ids.clear();
        *guard = Arc::new(cfg);
    }

    let account_id = fresh_account_id();
    let new_account = Account::new(account_id.clone());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let err = Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect_err("registration with disallowed curve ids must fail");
    let err_string = err.to_string();
    assert!(
        err_string.contains("crypto.curves.allowed_curve_ids"),
        "error should reference curve gating: {err_string}"
    );
}

#[test]
fn register_account_updates_space_directory_bindings() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("spaces", "bindings").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::register_bindings"));
    let dataspace = DataSpaceId::new(17);
    seed_manifest_record(&mut state.world, uaid, dataspace, |record| {
        record.lifecycle.mark_activated(5);
    });

    let account_id = fresh_account_id();
    let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("register account with UAID");
    tx.apply();
    block.commit().unwrap();

    let view = state.view();
    let bindings = view
        .world()
        .uaid_dataspaces()
        .get(&uaid)
        .expect("bindings exist after registration");
    let dataspace_entry = bindings
        .iter()
        .find(|(id, _)| **id == dataspace)
        .expect("dataspace should be present");
    assert!(
        dataspace_entry.1.contains(&account_id),
        "account must be bound to dataspace"
    );
}

#[test]
fn register_account_rejects_duplicate_uaid() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("uaid", "duplicates").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::duplicate"));
    let first_id = fresh_account_id();
    let first_account = NewAccount::new(first_id.clone()).with_uaid(Some(uaid));

    let second_id = fresh_account_id();
    let second_account = NewAccount::new(second_id.clone()).with_uaid(Some(uaid));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(first_account)
        .execute(&authority, &mut tx)
        .expect("register first account");

    let err = Register::account(second_account)
        .execute(&authority, &mut tx)
        .expect_err("duplicate UAID must be rejected");
    let err_string = err.to_string();
    assert!(
        err_string.contains("UAID"),
        "error should reference UAID conflict: {err_string}"
    );
    assert_eq!(
        tx.world.uaid_accounts.get(&uaid),
        Some(&first_id),
        "UAID index must retain the first account"
    );
    assert!(
        tx.world.accounts.get(&second_id).is_none(),
        "duplicate account should not be inserted"
    );

    tx.apply();
    block.commit().expect("commit block");

    let view = state.view();
    assert_eq!(view.world().uaid_accounts().get(&uaid), Some(&first_id));
}

fn register_unregistration_test_account(
    transaction: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    account_id: &AccountId,
) {
    Register::account(NewAccount::new(account_id.clone()))
        .execute(authority, transaction)
        .expect("register account");
}

#[test]
fn unregister_account_removes_space_directory_bindings() {
    let (mut state, _domain_id, authority) = seeded_domain_state("spaces", "cleanup");

    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::unregister_bindings"));
    let dataspace = DataSpaceId::new(21);
    seed_manifest_record(&mut state.world, uaid, dataspace, |record| {
        record.lifecycle.mark_activated(3);
    });

    let account_id = fresh_account_id();
    let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("register account");
    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister account");
    tx.apply();
    block.commit().unwrap();

    let view = state.view();
    assert!(
        view.world().uaid_dataspaces().get(&uaid).is_none(),
        "bindings should be removed after account deletion"
    );
    assert!(
        view.world().uaid_accounts().get(&uaid).is_none(),
        "UAID index should be cleared after account deletion"
    );
}

#[test]
fn unregister_account_removes_owned_nfts_and_asset_metadata() {
    let (mut state, domain_id, authority) = seeded_domain_state("cleanup", "world");

    let other_domain_id: DomainId = DomainId::try_new("other", "world").expect("domain id");
    seed_domain(&mut state, &other_domain_id, &authority);

    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);

    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().unwrap());
    register_numeric_asset_definition(&mut tx, &authority, &asset_def_id);
    let asset_id = AssetId::new(asset_def_id.clone(), account_id.clone());
    let quantity = Quantity::from(5_u32);
    let asset = Asset::new(asset_id.clone(), quantity.clone());
    let (asset_id, asset_value) = asset.into_key_value();
    tx.world.assets.insert(asset_id.clone(), asset_value);
    tx.world.track_asset_holder(&asset_id);
    tx.world
        .increase_asset_total_amount(&asset_def_id, &quantity)
        .expect("fixture asset total must match the inserted balance");

    let key: Name = "tag".parse().unwrap();
    let value = Json::from(norito::json!("owned"));
    let mut metadata = Metadata::default();
    metadata.insert(key, value);
    tx.world.asset_metadata.insert(asset_id.clone(), metadata);

    let nft_id = NftId::new(other_domain_id.clone(), "dragon".parse().unwrap());
    let nft = Nft {
        id: nft_id.clone(),
        content: Metadata::default(),
        owned_by: account_id.clone(),
    };
    let (nft_id, nft_value) = nft.into_key_value();
    tx.world.insert_nft_entry(nft_id.clone(), nft_value);

    tx.nexus.fees.fee_sink_account_id = authority.to_string();
    tx.nexus.staking.stake_escrow_account_id = authority.to_string();
    tx.nexus.staking.slash_sink_account_id = authority.to_string();

    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister account");

    assert!(
        tx.world.assets.get(&asset_id).is_none(),
        "asset should be removed"
    );
    assert!(
        tx.world.asset_metadata.get(&asset_id).is_none(),
        "asset metadata should be removed with asset"
    );
    assert!(
        tx.world.nfts.get(&nft_id).is_none(),
        "owned NFT should be removed"
    );
}

#[test]
fn unregister_account_removes_foreign_nft_permissions_from_accounts_and_roles() {
    let (mut state, _domain_id, authority) = seeded_domain_state("cleanup", "world");

    let foreign_domain_id: DomainId = DomainId::try_new("foreign", "world").expect("domain id");
    seed_domain(&mut state, &foreign_domain_id, &authority);

    let holder_domain: DomainId = DomainId::try_new("holders", "world").expect("domain id");
    seed_domain(&mut state, &holder_domain, &authority);

    let account_id = fresh_account_id();
    let holder_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(NewAccount::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register target account");
    Register::account(NewAccount::new(holder_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register holder account");

    let nft_id = NftId::new(foreign_domain_id, "dragon".parse().unwrap());
    let nft = Nft {
        id: nft_id.clone(),
        content: Metadata::default(),
        owned_by: account_id.clone(),
    };
    let (nft_id, nft_value) = nft.into_key_value();
    tx.world.insert_nft_entry(nft_id.clone(), nft_value);

    let permission: Permission = iroha_executor_data_model::permission::nft::CanTransferNft {
        nft: nft_id.clone(),
    }
    .into();
    Grant::account_permission(permission.clone(), holder_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant permission to holder");

    let role_id: RoleId = "NFT_CLEANUP".parse().expect("role id");
    Register::role(Role::new(role_id.clone(), holder_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register role");
    Grant::role_permission(permission.clone(), role_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant permission to role");

    assert!(
        tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|perms| perms.contains(&permission)),
        "holder should have permission before unregister"
    );
    let role = tx.world.roles.get(&role_id).expect("role should exist");
    assert!(
        role.permissions().any(|perm| perm == &permission),
        "role should include permission before unregister"
    );

    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister account");

    assert!(
        tx.world.nfts.get(&nft_id).is_none(),
        "foreign-domain NFT owned by removed account should be removed"
    );
    assert!(
        !tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|perms| perms.contains(&permission)),
        "holder permission should be removed"
    );
    let role = tx.world.roles.get(&role_id).expect("role should exist");
    assert!(
        !role.permissions().any(|perm| perm == &permission),
        "role permission should be removed"
    );
    assert!(
        !role.permission_epochs().contains_key(&permission),
        "permission epochs should be pruned"
    );
}

#[test]
fn unregister_account_rejects_when_account_owns_domain() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id");
    let external_domain: DomainId = DomainId::try_new("external", "world").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let account_id = fresh_account_id();
    seed_domain(&mut state, &external_domain, &account_id);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account owning a domain must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("owns domain"),
        "error should explain ownership conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_immutable_governance_lock_custody_after_config_change() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let custody_account = fresh_account_id();
    let owner = (*BOB_ID).clone();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(NewAccount::new(custody_account.clone()))
        .execute(&authority, &mut tx)
        .expect("register retained custody account");

    let locks = governance_lock_fixture(owner, tx.gov.voting_asset_id.clone(), &custody_account);
    tx.world
        .governance_locks
        .insert("retained-account-custody".to_owned(), locks);
    tx.gov.bond_escrow_account = authority.clone();
    tx.gov.slash_receiver_account = authority.clone();

    let err = Unregister::account(custody_account.clone())
        .execute(&authority, &mut tx)
        .expect_err("immutable lock custody account must remain registered");
    assert!(
        err.to_string()
            .contains("retained by immutable governance lock custody"),
        "error should identify retained lock custody: {err}"
    );
    assert!(
        tx.world.accounts.get(&custody_account).is_some(),
        "custody account must remain after rejected unregister"
    );
}

#[derive(Clone, Copy)]
enum ValidationFeeUnregisterSubject {
    CustodyAccounts,
    VotingAsset,
    Domain,
}

fn assert_validation_fee_proposal_retains_subject(subject: ValidationFeeUnregisterSubject) {
    for fixture_kind in [
        ValidationFeeProposalFixtureKind::Policy,
        ValidationFeeProposalFixtureKind::PayoutLifecycle,
    ] {
        for status in [
            GovernanceProposalStatus::Proposed,
            GovernanceProposalStatus::Approved,
        ] {
            let state = test_state();
            let authority = (*ALICE_ID).clone();
            let mut block = test_block(&state);
            let mut tx = block.transaction();
            let targets = register_validation_fee_unregister_targets(&authority, &mut tx);
            let rules = validation_fee_unregister_rules(&targets);
            let proposal_id =
                insert_validation_fee_unregister_proposal(&mut tx, fixture_kind, status, &rules);
            assert!(
                tx.world.governance_locks.iter().next().is_none(),
                "zero-lock regression fixture must not rely on ballot custody"
            );
            drift_validation_fee_governance_config(&mut tx);
            assert_validation_fee_governance_config_drift(&tx, &rules);

            match subject {
                ValidationFeeUnregisterSubject::CustodyAccounts => {
                    for (reference, account_id) in [
                        ("bond escrow", &targets.bond_escrow_account),
                        ("slash receiver", &targets.slash_receiver_account),
                    ] {
                        let err = Unregister::account(account_id.clone())
                            .execute(&authority, &mut tx)
                            .expect_err("retained proposal custody must block account removal");
                        assert!(
                            err.to_string()
                                .contains("retained by immutable validation-fee proposal custody"),
                            "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its \
                             {reference} account without locks: {err}"
                        );
                        assert!(
                            tx.world.accounts.get(account_id).is_some(),
                            "{reference} account must remain after rejected unregister"
                        );
                    }
                }
                ValidationFeeUnregisterSubject::VotingAsset => {
                    let err = Unregister::asset_definition(targets.voting_asset_id.clone())
                        .execute(&authority, &mut tx)
                        .expect_err("retained proposal rules must block asset-definition removal");
                    assert!(
                        err.to_string()
                            .contains("retained by immutable validation-fee proposal custody"),
                        "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its voting \
                         asset without locks: {err}"
                    );
                    assert!(
                        tx.world
                            .asset_definitions
                            .get(&targets.voting_asset_id)
                            .is_some(),
                        "voting asset definition must remain after rejected unregister"
                    );
                }
                ValidationFeeUnregisterSubject::Domain => {
                    let err = Unregister::domain(targets.domain_id.clone())
                        .execute(&authority, &mut tx)
                        .expect_err(
                            "domain removal must retain validation-fee proposal rule references",
                        );
                    assert!(
                        err.to_string()
                            .contains("retained by immutable validation-fee proposal custody"),
                        "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its voting \
                         asset domain without locks: {err}"
                    );
                    assert!(
                        tx.world.domains.get(&targets.domain_id).is_some(),
                        "referenced domain must remain after rejected unregister"
                    );
                    assert!(
                        tx.world
                            .asset_definitions
                            .get(&targets.voting_asset_id)
                            .is_some(),
                        "referenced asset definition must remain after rejected domain unregister"
                    );
                }
            }
        }
    }
}

#[test]
fn unregister_account_rejects_zero_lock_validation_fee_proposal_custody_after_config_change() {
    assert_validation_fee_proposal_retains_subject(ValidationFeeUnregisterSubject::CustodyAccounts);
}

#[test]
fn unregister_asset_definition_rejects_zero_lock_validation_fee_proposal_rules_after_config_change()
{
    assert_validation_fee_proposal_retains_subject(ValidationFeeUnregisterSubject::VotingAsset);
}

#[test]
fn unregister_domain_rejects_zero_lock_validation_fee_proposal_rules_after_config_change() {
    assert_validation_fee_proposal_retains_subject(ValidationFeeUnregisterSubject::Domain);
}

#[derive(Clone, Copy)]
enum AccountPermissionCleanupFixture {
    ReadAccount,
    CitizenService,
    ModifyMetadata,
}

fn assert_unregister_account_prunes_permission(fixture: AccountPermissionCleanupFixture) {
    let (mut state, _domain_id, authority) = seeded_domain_state("cleanup", "world");
    if matches!(fixture, AccountPermissionCleanupFixture::ModifyMetadata) {
        let retained_domain = DomainId::try_new("retained", "world").expect("retained domain id");
        seed_domain(&mut state, &retained_domain, &authority);
    }
    let holder_domain = DomainId::try_new("holders", "world").expect("holder domain id");
    seed_domain(&mut state, &holder_domain, &authority);

    let account_id = fresh_account_id();
    let holder_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    for registered_id in [&account_id, &holder_id] {
        Register::account(NewAccount::new(registered_id.clone()))
            .execute(&authority, &mut tx)
            .expect("register permission cleanup account");
    }

    let (permission, role_name): (Permission, &str) = match fixture {
        AccountPermissionCleanupFixture::ReadAccount => (
            iroha_executor_data_model::permission::query::CanReadAccountData {
                account: account_id.clone(),
            }
            .into(),
            "ACCOUNT_CLEANUP",
        ),
        AccountPermissionCleanupFixture::CitizenService => (
            iroha_executor_data_model::permission::governance::CanRecordCitizenService {
                owner: account_id.clone(),
            }
            .into(),
            "CITIZEN_SERVICE_CLEANUP",
        ),
        AccountPermissionCleanupFixture::ModifyMetadata => (
            iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                account: account_id.clone(),
            }
            .into(),
            "CROSS_DOMAIN_PRESERVE",
        ),
    };
    if matches!(fixture, AccountPermissionCleanupFixture::ReadAccount) {
        assert!(
            iroha_executor_data_model::permission::query::CanReadAccountData::try_from(&permission)
                .is_ok(),
            "permission should decode as CanReadAccountData"
        );
    }

    Grant::account_permission(permission.clone(), holder_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant permission to holder");
    let role_id: RoleId = role_name.parse().expect("role id");
    Register::role(Role::new(role_id.clone(), holder_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register role");
    Grant::role_permission(permission.clone(), role_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant permission to role");
    assert!(
        tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|permissions| permissions.contains(&permission)),
        "holder should have permission before unregister"
    );
    assert!(
        tx.world
            .roles
            .get(&role_id)
            .expect("role should exist")
            .permissions()
            .any(|candidate| candidate == &permission),
        "role should include permission before unregister"
    );

    Unregister::account(account_id)
        .execute(&authority, &mut tx)
        .expect("unregister account");
    assert!(
        !tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|permissions| permissions.contains(&permission)),
        "holder permission should be removed"
    );
    let role = tx.world.roles.get(&role_id).expect("role should exist");
    assert!(
        !role.permissions().any(|candidate| candidate == &permission),
        "role permission should be removed"
    );
    assert!(
        !role.permission_epochs().contains_key(&permission),
        "permission epoch should be pruned"
    );
}

#[test]
fn unregister_account_removes_account_read_permissions_from_accounts_and_roles() {
    assert_unregister_account_prunes_permission(AccountPermissionCleanupFixture::ReadAccount);
}

#[test]
fn unregister_account_removes_citizen_service_permissions_from_accounts_and_roles() {
    assert_unregister_account_prunes_permission(AccountPermissionCleanupFixture::CitizenService);
}

#[test]
fn unregister_account_removes_permissions_for_deleted_account() {
    assert_unregister_account_prunes_permission(AccountPermissionCleanupFixture::ModifyMetadata);
}

#[test]
fn unregister_account_rejects_when_account_owns_asset_definition() {
    let (state, domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(domain_id.clone(), "bond".parse().unwrap());
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);
    register_numeric_asset_definition(&mut tx, &authority, &asset_def_id);
    tx.world
        .asset_definition_mut(&asset_def_id)
        .expect("definition exists")
        .set_owned_by(account_id.clone());
    tx.world
        .replace_asset_definition_owner_index(&asset_def_id, &authority, &account_id);

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account owning an asset definition must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("owns asset definition"),
        "error should explain ownership conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_contract_deployment_nonce_state() {
    let (state, _domain_id, authority) = seeded_domain_state("contract_deployer", "world");

    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);

    let nonce_key: Name = iroha_data_model::smart_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY
        .parse()
        .expect("contract deployment nonce key");
    tx.world
        .account_mut(&account_id)
        .expect("registered account")
        .insert(nonce_key.clone(), Json::new(1_u64));

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("contract deployer identity must retain its monotonic nonce state");
    let err_string = err.to_string();
    assert!(
        err_string.contains("contract deployment nonce state")
            && err_string.contains("address monotonicity"),
        "error should explain the deployment replay invariant: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account and nonce must remain after rejected unregister"
    );
    assert_eq!(
        tx.world
            .account(&account_id)
            .expect("account remains")
            .metadata()
            .get(&nonce_key),
        Some(&Json::new(1_u64)),
        "deployment nonce must remain unchanged"
    );
}

#[derive(Clone, Copy)]
enum ProtectedAccountFixture {
    GovernanceBondEscrow,
    GovernanceViralIncentivePool,
    OracleRewardPool,
    NexusFeeSink,
    InvalidNexusFeeSinkLiteral,
    NexusStakingEscrow,
    NexusStakingSlashSink,
    ContentPublishAllow,
    SorafsTelemetrySubmitter,
    ConfiguredSorafsProviderOwner,
    CitizenshipRecord,
    PublicLaneValidator,
    PublicLaneReward,
    RewardClaimAssetOwner,
}

fn assert_protected_account_cannot_be_unregistered(
    fixture: ProtectedAccountFixture,
    unregister_expectation: &str,
    error_fragment: &str,
    error_context: &str,
) {
    let (state, domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);

    match fixture {
        ProtectedAccountFixture::GovernanceBondEscrow => {
            tx.gov.bond_escrow_account = account_id.clone();
        }
        ProtectedAccountFixture::GovernanceViralIncentivePool => {
            tx.gov.viral_incentives.incentive_pool_account = account_id.clone();
        }
        ProtectedAccountFixture::OracleRewardPool => {
            tx.oracle.economics.reward_pool = account_id.clone();
        }
        ProtectedAccountFixture::NexusFeeSink
        | ProtectedAccountFixture::NexusStakingEscrow
        | ProtectedAccountFixture::NexusStakingSlashSink => {
            let helper_account_id = fresh_account_id();
            Register::account(NewAccount::new(helper_account_id.clone()))
                .execute(&authority, &mut tx)
                .expect("register helper account");
            tx.nexus.fees.fee_sink_account_id = match fixture {
                ProtectedAccountFixture::NexusFeeSink => account_id.to_string(),
                _ => helper_account_id.to_string(),
            };
            tx.nexus.staking.stake_escrow_account_id = match fixture {
                ProtectedAccountFixture::NexusStakingEscrow => account_id.to_string(),
                _ => helper_account_id.to_string(),
            };
            tx.nexus.staking.slash_sink_account_id = match fixture {
                ProtectedAccountFixture::NexusStakingSlashSink => account_id.to_string(),
                _ => helper_account_id.to_string(),
            };
        }
        ProtectedAccountFixture::InvalidNexusFeeSinkLiteral => {
            tx.nexus.fees.fee_sink_account_id = "not-an-account-literal".to_owned();
        }
        ProtectedAccountFixture::ContentPublishAllow => {
            tx.content.publish_allow_accounts = vec![account_id.clone()];
        }
        ProtectedAccountFixture::SorafsTelemetrySubmitter => {
            tx.gov.sorafs_telemetry.submitters = vec![account_id.clone()];
        }
        ProtectedAccountFixture::ConfiguredSorafsProviderOwner => {
            let provider_id = iroha_data_model::sorafs::capacity::ProviderId::new([0xD4; 32]);
            tx.gov
                .sorafs_provider_owners
                .insert(provider_id, account_id.clone());
        }
        ProtectedAccountFixture::CitizenshipRecord => {
            tx.world.citizens.insert(
                account_id.clone(),
                crate::state::CitizenshipRecord::new(account_id.clone(), 100_u64.into(), 1),
            );
        }
        ProtectedAccountFixture::PublicLaneValidator => {
            tx.world.public_lane_validators.insert(
                (LaneId::SINGLE, account_id.clone()),
                iroha_data_model::nexus::PublicLaneValidatorRecord {
                    lane_id: LaneId::SINGLE,
                    validator: account_id.clone(),
                    peer_id: PeerId::from(account_id.expect_single_signatory().clone()),
                    stake_account: account_id.clone(),
                    total_stake: Quantity::from(1_u32),
                    self_stake: Quantity::from(1_u32),
                    metadata: Metadata::default(),
                    status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
                    activation_epoch: Some(1),
                    activation_height: Some(1),
                    last_reward_epoch: None,
                },
            );
        }
        ProtectedAccountFixture::PublicLaneReward => {
            tx.world.public_lane_rewards.insert(
                (LaneId::SINGLE, 1),
                public_lane_reward_record(
                    LaneId::SINGLE,
                    AssetDefinitionId::new(domain_id.clone(), "fee".parse().unwrap()),
                    &account_id,
                ),
            );
        }
        ProtectedAccountFixture::RewardClaimAssetOwner => {
            tx.world.public_lane_reward_claims.insert(
                (
                    LaneId::SINGLE,
                    authority.clone(),
                    AssetId::new(
                        AssetDefinitionId::new(domain_id.clone(), "fee".parse().unwrap()),
                        account_id.clone(),
                    ),
                ),
                1,
            );
        }
    }

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err(unregister_expectation);
    let err_string = err.to_string();
    assert!(
        err_string.contains(error_fragment),
        "{error_context}: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_is_governance_bond_escrow_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::GovernanceBondEscrow,
        "governance bond escrow account must not be unregistered",
        "governance bond escrow account",
        "error should explain governance bond escrow conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_governance_viral_incentive_pool_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::GovernanceViralIncentivePool,
        "governance viral incentive pool account must not be unregistered",
        "governance viral incentive pool account",
        "error should explain governance viral incentive pool conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_oracle_reward_pool() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::OracleRewardPool,
        "oracle reward pool account must not be unregistered",
        "oracle reward pool account",
        "error should explain oracle reward-pool conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_nexus_fee_sink_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::NexusFeeSink,
        "nexus fee sink account must not be unregistered",
        "nexus fee sink account",
        "error should explain nexus fee-sink conflict",
    );
}

#[test]
fn unregister_account_rejects_when_nexus_fee_sink_account_is_configured() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let sink_domain: DomainId = DomainId::try_new("sink", "world").expect("domain id");
    let remove_domain: DomainId = DomainId::try_new("remove", "world").expect("domain id");
    seed_domain(&mut state, &sink_domain, &authority);
    seed_domain(&mut state, &remove_domain, &authority);

    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(NewAccount::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register configured account");
    tx.nexus.fees.fee_sink_account_id = account_id.to_string();
    tx.nexus.staking.stake_escrow_account_id = account_id.to_string();
    tx.nexus.staking.slash_sink_account_id = account_id.to_string();

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("configured account must remain protected");
    let err_string = err.to_string();
    assert!(
        err_string.contains("nexus fee sink account"),
        "error should explain nexus fee-sink conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "configured sink account should remain"
    );
}

#[test]
fn unregister_account_rejects_when_nexus_fee_sink_literal_is_invalid() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::InvalidNexusFeeSinkLiteral,
        "invalid nexus fee sink literal must fail closed",
        "invalid nexus.fees.fee_sink_account_id account literal",
        "error should explain invalid nexus fee-sink literal",
    );
}

#[test]
fn unregister_account_allows_unrelated_account_when_fee_sink_is_different_account() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let remove_domain: DomainId = DomainId::try_new("remove", "world").expect("domain id");
    let sink_domain: DomainId = DomainId::try_new("sink", "world").expect("domain id");
    seed_domain(&mut state, &remove_domain, &authority);
    seed_domain(&mut state, &sink_domain, &authority);

    let remove_account_id = fresh_account_id();
    let sink_account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(NewAccount::new(sink_account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register sink account");
    Register::account(NewAccount::new(remove_account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register removal candidate account");
    tx.nexus.fees.fee_sink_account_id = sink_account_id.to_string();

    Unregister::account(remove_account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unrelated account should not be blocked by the configured sink account");
    assert!(
        tx.world.accounts.get(&remove_account_id).is_none(),
        "removal candidate should be deleted"
    );
    assert!(
        tx.world.accounts.get(&sink_account_id).is_some(),
        "configured sink account should remain"
    );
}

#[test]
fn unregister_account_rejects_when_account_is_nexus_staking_escrow_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::NexusStakingEscrow,
        "nexus staking escrow account must not be unregistered",
        "nexus staking escrow account",
        "error should explain nexus staking-escrow conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_nexus_staking_slash_sink_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::NexusStakingSlashSink,
        "nexus staking slash sink account must not be unregistered",
        "nexus staking slash sink account",
        "error should explain nexus staking slash-sink conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_offline_escrow_account() {
    let (state, domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let asset_definition_id = AssetDefinitionId::new(domain_id.clone(), "usd".parse().unwrap());
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);
    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);
    tx.settlement
        .offline
        .escrow_accounts
        .insert(asset_definition_id, account_id.clone());

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("offline escrow account must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("offline escrow account"),
        "error should explain offline escrow conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_metadata_derived_offline_escrow_without_config_binding() {
    let chain_id: ChainId = "offline-escrow-testnet".parse().expect("chain id");
    let domain_id: DomainId = DomainId::try_new("offline", "world").expect("domain id");
    let authority = (*ALICE_ID).clone();
    let asset_definition_id = AssetDefinitionId::new(
        domain_id.clone(),
        "usd".parse().expect("asset definition name"),
    );
    let escrow_account_id =
        iroha_data_model::offline::offline_escrow_account_id(&chain_id, &asset_definition_id);
    let metadata = offline_enabled_metadata();
    let mut asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name(asset_definition_id.name().to_string())
        .build(&authority);
    asset_definition.metadata = metadata;
    let world = World::with_assets(
        [Domain::new(domain_id).build(&authority)],
        [Account::new(escrow_account_id.clone()).build(&authority)],
        [asset_definition],
        [],
        [],
    );
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query, chain_id);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    assert!(
        tx.settlement.offline.escrow_accounts.is_empty(),
        "test must exercise metadata-derived escrow without config binding"
    );

    let err = Unregister::account(escrow_account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("metadata-derived offline escrow account must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("deterministic offline escrow account"),
        "error should explain metadata-derived offline escrow conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&escrow_account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_is_content_publish_allow_account() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::ContentPublishAllow,
        "content publish allow-list account must not be unregistered",
        "content publish allow-list account",
        "error should explain content publish-allow conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_sorafs_telemetry_submitter() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::SorafsTelemetrySubmitter,
        "SoraFS telemetry submitter account must not be unregistered",
        "SoraFS telemetry submitter",
        "error should explain telemetry-submitter conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_configured_sorafs_provider_owner() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::ConfiguredSorafsProviderOwner,
        "configured SoraFS provider-owner account must not be unregistered",
        "configured as SoraFS provider owner",
        "error should explain configured provider-owner conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_owns_sorafs_provider() {
    let (state, _domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let provider_id = iroha_data_model::sorafs::capacity::ProviderId::new([0xB1; 32]);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);
    tx.world
        .provider_owners
        .insert(provider_id, account_id.clone());

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account owning a provider must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("owns SoraFS provider"),
        "error should explain ownership conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_citizenship_record() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::CitizenshipRecord,
        "account with citizenship record must not be unregistered",
        "active citizenship record",
        "error should explain citizenship conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_has_public_lane_validator_state() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::PublicLaneValidator,
        "account with validator stake state must not be unregistered",
        "public-lane validator stake state",
        "error should explain staking conflict",
    );
}

#[test]
fn unregister_account_ignores_mismatched_public_lane_validator_row() {
    let (state, _domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);
    tx.world.public_lane_validators.insert(
        (LaneId::SINGLE, account_id.clone()),
        iroha_data_model::nexus::PublicLaneValidatorRecord {
            lane_id: LaneId::new(1),
            validator: account_id.clone(),
            peer_id: PeerId::from(account_id.expect_single_signatory().clone()),
            stake_account: account_id.clone(),
            total_stake: Quantity::from(1_u32),
            self_stake: Quantity::from(1_u32),
            metadata: Metadata::default(),
            status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
            activation_epoch: Some(1),
            activation_height: Some(1),
            last_reward_epoch: None,
        },
    );

    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("mismatched validator row must not block account unregister");

    assert!(
        tx.world.accounts.get(&account_id).is_none(),
        "account should be unregistered when only malformed validator state references it"
    );
    let record = tx
        .world
        .public_lane_validators
        .get(&(LaneId::SINGLE, account_id))
        .expect("malformed validator row remains as stored");
    assert_eq!(record.lane_id, LaneId::new(1));
    assert!(matches!(
        record.status,
        iroha_data_model::nexus::PublicLaneValidatorStatus::Active
    ));
}

#[test]
fn unregister_account_rejects_when_account_has_public_lane_reward_record_state() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::PublicLaneReward,
        "account with public-lane reward state must not be unregistered",
        "public-lane reward ledger state",
        "error should explain reward-state conflict",
    );
}

#[test]
fn unregister_account_rejects_when_account_is_reward_claim_asset_owner() {
    assert_protected_account_cannot_be_unregistered(
        ProtectedAccountFixture::RewardClaimAssetOwner,
        "account referenced by reward-claim asset owner must not be unregistered",
        "public-lane reward claim state",
        "error should explain reward-claim conflict",
    );
}

#[test]
fn unregister_account_ignores_mismatched_public_lane_economic_rows() {
    let (state, domain_id, authority) = seeded_domain_state("owner", "world");

    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_unregistration_test_account(&mut tx, &authority, &account_id);
    tx.world.public_lane_stake_shares.insert(
        (LaneId::SINGLE, account_id.clone(), authority.clone()),
        iroha_data_model::nexus::PublicLaneStakeShare {
            lane_id: LaneId::new(1),
            validator: account_id.clone(),
            staker: authority.clone(),
            bonded: Quantity::from(1_u32),
            pending_unbonds: std::collections::BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
    tx.world.public_lane_rewards.insert(
        (LaneId::SINGLE, 1),
        public_lane_reward_record(
            LaneId::new(1),
            AssetDefinitionId::new(domain_id.clone(), "fee".parse().unwrap()),
            &account_id,
        ),
    );

    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("mismatched public-lane economic rows must not block account unregister");

    assert!(
        tx.world.accounts.get(&account_id).is_none(),
        "account should be unregistered when only malformed economic rows reference it"
    );
    assert!(
        tx.world
            .public_lane_stake_shares
            .get(&(LaneId::SINGLE, account_id.clone(), authority))
            .is_some(),
        "malformed stake-share row remains as stored"
    );
    assert!(
        tx.world
            .public_lane_rewards
            .get(&(LaneId::SINGLE, 1))
            .is_some(),
        "malformed reward row remains as stored"
    );
}
