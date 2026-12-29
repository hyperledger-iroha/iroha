use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use iroha_crypto::Hash;
use iroha_data_model::{
    account::{
        AccountAlias, AccountAliasDomain, AccountDetails, AccountId,
        AccountRekeyTransitionProvenance,
    },
    domain::DomainId,
    metadata::Metadata,
    name::Name,
    nexus::{AssetPermissionManifest, DataSpaceId, ManifestVersion, UniversalAccountId},
};

use super::*;

fn alias_in_domain(domain_id: &DomainId, label: Name) -> AccountAlias {
    AccountAlias::new(
        label,
        Some(AccountAliasDomain::new(domain_id.name().clone())),
        DataSpaceId::UNIVERSAL,
    )
}

#[test]
fn uaid_bindings_rebuilt_from_manifests_on_startup() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut world = World::default();

    let uaid = UniversalAccountId::from_hash(Hash::new("space-migration"));
    let dataspace = DataSpaceId::new(7);

    let signatory = crate::state::checked_keypair();
    let account_id = AccountId::new(signatory.public_key().clone());
    let details = AccountDetails::new(Metadata::default(), None, Some(uaid), Vec::new());
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));
    world.uaid_accounts.insert(uaid, account_id.clone());

    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 0,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let mut record = crate::nexus::space_directory::SpaceDirectoryManifestRecord::new(manifest);
    record.lifecycle.mark_activated(1);
    let mut set = crate::nexus::space_directory::SpaceDirectoryManifestSet::default();
    set.upsert(record);
    world.space_directory_manifests.insert(uaid, set);

    let pre_migration_empty = {
        let view = world.uaid_dataspaces.view();
        view.iter().next().is_none()
    };
    assert!(
        pre_migration_empty,
        "pre-migration world should not contain bindings"
    );

    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let binding_view = state.world.uaid_dataspaces.view();
    let mut iter = binding_view.iter();
    let (bound_uaid, bindings) = iter.next().expect("UAID entry must exist after migration");
    assert_eq!(*bound_uaid, uaid, "UAID key must match manifest record");

    let mut dataspace_iter = bindings.iter();
    let (bound_dataspace, accounts) = dataspace_iter
        .next()
        .expect("dataspace entry must exist after migration");
    assert_eq!(
        *bound_dataspace, dataspace,
        "dataspace id must match manifest record"
    );
    assert!(
        accounts.contains(&account_id),
        "account registered with UAID must be bound after migration"
    );
    assert!(
        dataspace_iter.next().is_none(),
        "only one dataspace expected"
    );
    assert!(iter.next().is_none(), "only one UAID entry expected");
}

#[test]
fn account_scope_directory_rebuilt_from_aliases_and_uaid_bindings_on_startup() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut world = World::default();

    let uaid = UniversalAccountId::from_hash(Hash::new("account-scope-migration"));
    let dataspace = DataSpaceId::new(7);
    let account_id = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let details = AccountDetails::new(Metadata::default(), None, Some(uaid), Vec::new());
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));
    world.uaid_accounts.insert(uaid, account_id.clone());

    let global_domain = DomainId::try_new("treasury", "universal").expect("global domain id");
    let global_alias = alias_in_domain(&global_domain, "public".parse().expect("alias label"));
    let private_alias = AccountAlias::new(
        "private".parse().expect("private alias label"),
        Some(AccountAliasDomain::new(
            "treasury".parse::<Name>().expect("private domain name"),
        )),
        dataspace,
    );
    world
        .account_aliases
        .insert(global_alias.clone(), account_id.clone());
    world
        .account_aliases
        .insert(private_alias.clone(), account_id.clone());
    world.account_aliases_by_account.insert(
        account_id.clone(),
        BTreeSet::from([global_alias.clone(), private_alias.clone()]),
    );

    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 0,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let mut record = crate::nexus::space_directory::SpaceDirectoryManifestRecord::new(manifest);
    record.lifecycle.mark_activated(1);
    let mut set = crate::nexus::space_directory::SpaceDirectoryManifestSet::default();
    set.upsert(record);
    world.space_directory_manifests.insert(uaid, set);

    assert!(
        world.account_scope_directory.view().iter().next().is_none(),
        "pre-migration world should not contain account scope entries",
    );

    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let entry = state
        .world
        .account_scope_directory
        .view()
        .get(&account_id)
        .cloned()
        .expect("account scope entry should be rebuilt on startup");
    let scopes = entry
        .iter()
        .map(|(dataspace_id, domains)| (*dataspace_id, domains.clone()))
        .collect::<BTreeMap<_, _>>();

    assert_eq!(
        scopes,
        BTreeMap::from([
            (
                DataSpaceId::UNIVERSAL,
                BTreeSet::from([AccountAliasDomain::new(
                    "treasury".parse::<Name>().expect("global domain name"),
                )]),
            ),
            (
                dataspace,
                BTreeSet::from([AccountAliasDomain::new(
                    "treasury".parse::<Name>().expect("private domain name"),
                )]),
            ),
        ]),
        "startup rebuild should merge alias domains with UAID-derived dataspace bindings",
    );
}

#[test]
fn scheduler_expires_due_manifests_and_clears_bindings() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let mut world = World::default();

    let uaid = UniversalAccountId::from_hash(Hash::new("space-scheduler"));
    let dataspace = DataSpaceId::new(11);

    let signatory = crate::state::checked_keypair();
    let account_id = AccountId::new(signatory.public_key().clone());
    let details = AccountDetails::new(Metadata::default(), None, Some(uaid), Vec::new());
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));
    world.uaid_accounts.insert(uaid, account_id.clone());

    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 0,
        activation_epoch: 3,
        expiry_epoch: Some(5),
        entries: Vec::new(),
    };
    let mut record = crate::nexus::space_directory::SpaceDirectoryManifestRecord::new(manifest);
    record.lifecycle.mark_activated(3);
    let mut set = crate::nexus::space_directory::SpaceDirectoryManifestSet::default();
    set.upsert(record);
    world.space_directory_manifests.insert(uaid, set);

    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    {
        let view = state.view();
        let bindings = view
            .world()
            .uaid_dataspaces()
            .get(&uaid)
            .expect("binding seeded at startup");
        assert!(
            bindings
                .iter()
                .any(|(id, accounts)| { *id == dataspace && accounts.contains(&account_id) })
        );
    }

    let header = BlockHeader::new(nonzero!(6_u64), None, None, None, 0, 0);
    {
        let block = state.block(header);
        // `State::block` runs the scheduler before returning; committing persists the expiry.
        block.commit().expect("commit block");
    }

    let view = state.view();
    let set = view
        .world()
        .space_directory_manifests()
        .get(&uaid)
        .expect("manifest persisted");
    let record = set
        .get(&dataspace)
        .expect("manifest entry retained after expiry");
    assert_eq!(
        record.lifecycle.expired_epoch,
        Some(5),
        "scheduler records the scheduled expiry epoch"
    );
    assert!(
        view.world().uaid_dataspaces().get(&uaid).is_none(),
        "scheduler removes bindings once manifest expires"
    );
}

#[test]
fn uaid_index_rejects_duplicates() {
    let mut world = World::default();

    let uaid = UniversalAccountId::from_hash(Hash::new("uaid::dup-index"));
    let first = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let second = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let first_details = AccountDetails::new(Metadata::default(), None, Some(uaid), Vec::new());
    let second_details = AccountDetails::new(Metadata::default(), None, Some(uaid), Vec::new());
    world
        .accounts
        .insert(first.clone(), AccountValue::new(first_details));
    world
        .accounts
        .insert(second.clone(), AccountValue::new(second_details));

    let err = world
        .rebuild_uaid_account_index()
        .expect_err("duplicate UAID should be rejected");
    assert!(
        err.contains("UAID"),
        "error should reference UAID conflict: {err}"
    );
}

#[test]
fn domain_selector_index_tracks_default_and_local_domains() {
    let mut world = World::default();
    let owner = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let default_domain = DomainId::try_new(
        iroha_data_model::account::address::DEFAULT_DOMAIN_NAME,
        "universal",
    )
    .expect("default domain id");
    let local_domain: DomainId =
        DomainId::try_new("wonderland", "universal").expect("local domain id");

    world.domains.insert(
        default_domain.clone(),
        Domain {
            id: default_domain.clone(),
            logo: None,
            metadata: Metadata::default(),
            owned_by: owner.clone(),
        },
    );
    world.domains.insert(
        local_domain.clone(),
        Domain {
            id: local_domain.clone(),
            logo: None,
            metadata: Metadata::default(),
            owned_by: owner,
        },
    );

    world
        .rebuild_domain_selector_index()
        .expect("domain selector rebuild");

    let default_selector =
        iroha_data_model::account::AccountDomainSelector::from_domain(&default_domain)
            .expect("default selector");
    let selectors = world.domain_selectors.view();
    assert_eq!(selectors.get(&default_selector), Some(&default_domain));

    let local_selector =
        iroha_data_model::account::AccountDomainSelector::from_domain(&local_domain)
            .expect("local selector");
    assert_eq!(selectors.get(&local_selector), Some(&local_domain));

    world
        .rebuild_domain_selector_index()
        .expect("domain selector rebuild (deterministic)");
    let selectors = world.domain_selectors.view();
    assert_eq!(selectors.get(&default_selector), Some(&default_domain));
    assert_eq!(selectors.get(&local_selector), Some(&local_domain));
}

#[test]
fn account_alias_index_rejects_duplicates() {
    let mut world = World::default();

    let domain_id: DomainId = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "primary".parse::<Name>().expect("label name"));
    let first = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let second = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let first_details =
        AccountDetails::new(Metadata::default(), Some(label.clone()), None, Vec::new());
    let second_details =
        AccountDetails::new(Metadata::default(), Some(label.clone()), None, Vec::new());
    world
        .accounts
        .insert(first.clone(), AccountValue::new(first_details));
    world
        .accounts
        .insert(second.clone(), AccountValue::new(second_details));
    world.account_aliases.insert(label.clone(), first.clone());
    world
        .account_rekey_records
        .insert(label.clone(), AccountRekeyRecord::new(label.clone(), first));

    let err = world
        .rebuild_account_alias_index()
        .expect_err("duplicate alias should be rejected");
    assert!(
        err.contains("Account primary label") && err.contains("bound to account"),
        "error should reference the conflicting primary binding: {err}"
    );
}

#[test]
fn account_alias_index_rejects_phone_like_labels() {
    let mut world = World::default();

    let domain_id: DomainId = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(
        &domain_id,
        "+819398553445".parse::<Name>().expect("label name"),
    );
    let account_id = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let details = AccountDetails::new(Metadata::default(), Some(label), None, Vec::new());
    world
        .accounts
        .insert(account_id, AccountValue::new(details));

    let err = world
        .rebuild_account_alias_index()
        .expect_err("PII-like alias should be rejected");
    assert!(
        err.contains("raw PII"),
        "error should mention raw PII: {err}"
    );
}

#[test]
fn account_alias_index_preserves_bound_aliases_from_storage() {
    let mut world = World::default();

    let domain_id: DomainId = DomainId::try_new("alias", "world").expect("domain id");
    let primary_label = alias_in_domain(
        &domain_id,
        "banking".parse::<Name>().expect("primary label name"),
    );
    let bound_label = alias_in_domain(
        &domain_id,
        "issuance".parse::<Name>().expect("bound label name"),
    );
    let account_id = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let details = AccountDetails::new(
        Metadata::default(),
        Some(primary_label.clone()),
        None,
        Vec::new(),
    );
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));
    world
        .account_aliases
        .insert(primary_label.clone(), account_id.clone());
    world
        .account_aliases
        .insert(bound_label.clone(), account_id.clone());
    world.account_rekey_records.insert(
        primary_label.clone(),
        AccountRekeyRecord::new(primary_label.clone(), account_id.clone()),
    );
    world.account_rekey_records.insert(
        bound_label.clone(),
        AccountRekeyRecord::new(bound_label.clone(), account_id.clone()),
    );

    world
        .rebuild_account_alias_index()
        .expect("stored bound alias should survive rebuild");

    assert_eq!(
        world.account_aliases.view().get(&primary_label),
        Some(&account_id),
        "primary label should remain indexed"
    );
    assert_eq!(
        world.account_aliases.view().get(&bound_label),
        Some(&account_id),
        "additional bound alias should survive rebuild"
    );
    let reverse = world
        .account_aliases_by_account
        .view()
        .get(&account_id)
        .cloned()
        .expect("reverse alias index should exist");
    assert_eq!(
        reverse,
        BTreeSet::from([bound_label, primary_label]),
        "reverse alias index should include both primary and bound aliases"
    );
}

#[test]
fn account_rekey_rebuild_rejects_alias_binding_without_continuity_record() {
    let mut world = World::default();

    let domain_id: DomainId = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "cbdc".parse::<Name>().expect("label name"));
    let member_a = iroha_data_model::account::MultisigMember::new(
        crate::state::checked_keypair().public_key().clone(),
        1,
    )
    .expect("multisig member");
    let member_b = iroha_data_model::account::MultisigMember::new(
        crate::state::checked_keypair().public_key().clone(),
        1,
    )
    .expect("multisig member");
    let policy = iroha_data_model::account::MultisigPolicy::new(2, vec![member_a, member_b])
        .expect("multisig policy");
    let account_id = AccountId::new_multisig(policy);
    let details = AccountDetails::new(Metadata::default(), Some(label.clone()), None, Vec::new());
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));
    world
        .account_aliases
        .insert(label.clone(), account_id.clone());

    world
        .rebuild_account_alias_index()
        .expect("alias index rebuild should succeed");
    let error = world
        .rebuild_account_rekey_records()
        .expect_err("startup must not fabricate missing controller continuity");
    assert!(error.contains("missing its continuity record"), "{error}");
}

#[test]
fn account_rekey_rebuild_rejects_stale_continuity_record() {
    let mut world = World::default();

    let domain_id: DomainId = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "treasury".parse::<Name>().expect("label name"));
    let first_id = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let second_key = crate::state::checked_keypair();
    let second_id = AccountId::new(second_key.public_key().clone());

    let first_details = AccountDetails::new(Metadata::default(), None, None, Vec::new());
    let second_details =
        AccountDetails::new(Metadata::default(), Some(label.clone()), None, Vec::new());
    world
        .accounts
        .insert(first_id.clone(), AccountValue::new(first_details));
    world
        .accounts
        .insert(second_id.clone(), AccountValue::new(second_details));
    world
        .account_aliases
        .insert(label.clone(), second_id.clone());
    world.account_rekey_records.insert(
        label.clone(),
        AccountRekeyRecord::new(label.clone(), first_id.clone()),
    );

    world
        .rebuild_account_alias_index()
        .expect("alias index rebuild should succeed");
    let error = world
        .rebuild_account_rekey_records()
        .expect_err("startup must not repoint stale controller continuity");
    assert!(error.contains("continuity record points"), "{error}");
}

#[test]
fn account_rekey_rebuild_normalizes_legacy_history_as_non_authorizing() {
    let mut world = World::default();
    let domain_id = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "legacy".parse().expect("label"));
    let retired = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let active = AccountId::new(crate::state::checked_keypair().public_key().clone());
    world.accounts.insert(
        active.clone(),
        AccountValue::new(AccountDetails::new(
            Metadata::default(),
            Some(label.clone()),
            None,
            Vec::new(),
        )),
    );
    world.account_aliases.insert(label.clone(), active.clone());
    let mut legacy = AccountRekeyRecord::new(label.clone(), retired)
        .repoint_for_account_id_rekey(active)
        .expect("fixture transition");
    legacy.transition_provenance.clear();
    world.account_rekey_records.insert(label.clone(), legacy);

    world
        .rebuild_account_rekey_records()
        .expect("legacy record must normalize deterministically");

    assert_eq!(
        world
            .account_rekey_records
            .view()
            .get(&label)
            .expect("normalized record")
            .transition_provenance,
        vec![AccountRekeyTransitionProvenance::LegacyUnspecified]
    );
}

#[test]
fn account_rekey_rebuild_rejects_live_retired_predecessor_and_ambiguous_targets() {
    let mut live_predecessor_world = World::default();
    let domain_id = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "retirement".parse().expect("label"));
    let predecessor = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let active = AccountId::new(crate::state::checked_keypair().public_key().clone());
    for account_id in [&predecessor, &active] {
        live_predecessor_world.accounts.insert(
            account_id.clone(),
            AccountValue::new(AccountDetails::new(
                Metadata::default(),
                None,
                None,
                Vec::new(),
            )),
        );
    }
    live_predecessor_world
        .account_aliases
        .insert(label.clone(), active.clone());
    live_predecessor_world.account_rekey_records.insert(
        label.clone(),
        AccountRekeyRecord::new(label.clone(), predecessor.clone())
            .repoint_for_account_id_rekey(active)
            .expect("fixture transition"),
    );
    let error = live_predecessor_world
        .rebuild_account_rekey_records()
        .expect_err("an account-id rekey predecessor must be retired");
    assert!(error.contains("independently live account"), "{error}");

    let mut ambiguous_world = World::default();
    let first_label = alias_in_domain(&domain_id, "first".parse().expect("label"));
    let second_label = alias_in_domain(&domain_id, "second".parse().expect("label"));
    let first_active = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let second_active = AccountId::new(crate::state::checked_keypair().public_key().clone());
    for account_id in [&first_active, &second_active] {
        ambiguous_world.accounts.insert(
            account_id.clone(),
            AccountValue::new(AccountDetails::new(
                Metadata::default(),
                None,
                None,
                Vec::new(),
            )),
        );
    }
    for (label, active) in [(first_label, first_active), (second_label, second_active)] {
        ambiguous_world
            .account_aliases
            .insert(label.clone(), active.clone());
        ambiguous_world.account_rekey_records.insert(
            label.clone(),
            AccountRekeyRecord::new(label.clone(), predecessor.clone())
                .repoint_for_account_id_rekey(active)
                .expect("fixture transition"),
        );
    }
    let error = ambiguous_world
        .rebuild_account_rekey_records()
        .expect_err("one predecessor cannot target two active accounts");
    assert!(error.contains("ambiguously targets"), "{error}");
}

#[test]
fn account_rekey_rebuild_rejects_malformed_or_cyclic_active_suffix() {
    let domain_id = DomainId::try_new("alias", "world").expect("domain id");
    let label = alias_in_domain(&domain_id, "cycle".parse().expect("label"));
    let first = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let active = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let mut malformed_world = World::default();
    malformed_world.accounts.insert(
        active.clone(),
        AccountValue::new(AccountDetails::new(
            Metadata::default(),
            None,
            None,
            Vec::new(),
        )),
    );
    malformed_world
        .account_aliases
        .insert(label.clone(), active.clone());
    let intermediate = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let mut malformed = AccountRekeyRecord::new(label.clone(), first.clone())
        .repoint_for_account_id_rekey(intermediate)
        .expect("first transition")
        .repoint_for_account_id_rekey(active.clone())
        .expect("second transition");
    malformed.transition_provenance.pop();
    malformed_world
        .account_rekey_records
        .insert(label.clone(), malformed);
    let error = malformed_world
        .rebuild_account_rekey_records()
        .expect_err("partial provenance must fail");
    assert!(error.contains("malformed provenance"), "{error}");

    let mut cyclic_world = World::default();
    cyclic_world.accounts.insert(
        active.clone(),
        AccountValue::new(AccountDetails::new(
            Metadata::default(),
            None,
            None,
            Vec::new(),
        )),
    );
    cyclic_world
        .account_aliases
        .insert(label.clone(), active.clone());
    let mut cyclic = AccountRekeyRecord::new(label.clone(), first)
        .repoint_for_account_id_rekey(active.clone())
        .expect("fixture transition");
    cyclic.previous_account_ids.push(active);
    cyclic
        .transition_provenance
        .push(AccountRekeyTransitionProvenance::AccountIdRekey);
    cyclic_world.account_rekey_records.insert(label, cyclic);
    let error = cyclic_world
        .rebuild_account_rekey_records()
        .expect_err("active id in its predecessor suffix must fail");
    assert!(error.contains("cycle"), "{error}");
}

#[test]
fn opaque_id_index_rejects_missing_uaid() {
    let mut world = World::default();
    let account_id = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::missing-uaid"));
    let details = AccountDetails::new(Metadata::default(), None, None, vec![opaque]);
    world
        .accounts
        .insert(account_id.clone(), AccountValue::new(details));

    let err = world
        .rebuild_opaque_uaid_index()
        .expect_err("opaque IDs without UAID should be rejected");
    assert!(
        err.contains("without a UAID"),
        "error should mention missing UAID: {err}"
    );
}

#[test]
fn opaque_id_index_rejects_duplicate_entries() {
    let mut world = World::default();
    let uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-dupe"));
    let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::dupe"));

    let first = AccountId::new(crate::state::checked_keypair().public_key().clone());
    let second = AccountId::new(crate::state::checked_keypair().public_key().clone());

    let first_details = AccountDetails::new(Metadata::default(), None, Some(uaid), vec![opaque]);
    let second_details = AccountDetails::new(
        Metadata::default(),
        None,
        Some(UniversalAccountId::from_hash(Hash::new(
            "uaid::opaque-dupe-2",
        ))),
        vec![opaque],
    );

    world
        .accounts
        .insert(first.clone(), AccountValue::new(first_details));
    world
        .accounts
        .insert(second.clone(), AccountValue::new(second_details));

    let err = world
        .rebuild_opaque_uaid_index()
        .expect_err("duplicate opaque IDs should be rejected");
    assert!(
        err.contains("Opaque identifier"),
        "error should reference opaque conflict: {err}"
    );
}
