//! Fixtures use synthetic signers and the pinned gas custody identity.
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Registrable,
    account::{MultisigMember, MultisigPolicy, recovery::RecoveryGuardian},
    asset::{AssetBalancePolicy, AssetDefinitionId},
};
fn original(bytes: &[u8]) -> String {
    retired_literal(bytes, TAIRA_DISCRIMINANT).unwrap()
}
fn old(controller: &AccountController) -> String {
    original(&predecessor_id_bytes(controller).unwrap())
}
fn key(n: u8) -> iroha_crypto::PublicKey {
    KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
        .public_key()
        .clone()
}
fn single(n: u8) -> AccountController {
    AccountController::single(key(n))
}
fn policy() -> AccountController {
    AccountController::multisig(
        MultisigPolicy::new(
            3,
            vec![
                MultisigMember::new(key(3), 2).unwrap(),
                MultisigMember::new(key(5), 1).unwrap(),
            ],
        )
        .unwrap(),
    )
}
fn row(fields: &[(&str, Value)]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
fn store() -> Value {
    row(&[("blocks", row(&[])), ("revert", row(&[]))])
}
fn table<'a>(w: &'a mut Value, field: &str, image: &str) -> &'a mut Map {
    obj_mut(at(at(w, field).unwrap(), image).unwrap()).unwrap()
}
fn details(label: Option<AccountAlias>) -> Value {
    encode(&AccountDetails::new(
        Default::default(),
        label,
        None,
        Vec::new(),
    ))
    .unwrap()
}
fn label(name: &str) -> AccountAlias {
    json::from_str(&format!(
        r#"{{"label":"{name}","domain":null,"dataspace":1}}"#
    ))
    .unwrap()
}
fn record(alias: &AccountAlias, owner: &AccountController) -> Value {
    row(&[
        ("label", encode(alias).unwrap()),
        ("active_account_id", Value::String(old(owner))),
        (
            "active_signatory",
            encode(&owner.single_signatory().cloned()).unwrap(),
        ),
        ("previous_account_ids", Value::Array(vec![])),
        ("previous_signatories", Value::Array(vec![])),
        ("transition_provenance", Value::Array(vec![])),
    ])
}
fn fixture() -> (Value, AccountId) {
    let mut w = row(&[]);
    for k in FIELDS.into_iter().chain([
        "asset_escrows",
        "vpn_leases",
        "bonds",
        "nft_custody_records",
        "game_sessions",
    ]) {
        obj_mut(&mut w).unwrap().insert(k.to_owned(), store());
    }
    obj_mut(&mut w).unwrap().insert(
        "parameters".to_owned(),
        row(&[("blocks", row(&[])), ("revert", Value::Null)]),
    );
    let seed = super::super::genesis_escrow_seed().unwrap();
    let escrow = AccountId::protocol(domains::LOCALNET_GAS_CUSTODY, &[&seed]);
    let old_escrow =
        PredecessorDerivation::NonSigningKey(vec![seed]).retired_id(domains::LOCALNET_GAS_CUSTODY);
    let registrations = table(&mut w, "accounts", "blocks");
    registrations.insert(original(&old_escrow), details(None));
    registrations.insert(old(&single(2)), details(None));
    registrations.insert(old(&policy()), details(Some(label("primary"))));
    for name in ["primary", "secondary"] {
        let alias = label(name);
        let k = json::to_json(&alias).unwrap();
        table(&mut w, "account_aliases", "blocks").insert(k.clone(), Value::String(old(&policy())));
        table(&mut w, "account_rekey_records", "blocks").insert(k, record(&alias, &policy()));
    }
    (w, escrow)
}

#[test]
fn translates_holdings_aliases_prior_image_and_weighted_policy_together() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let asset: AssetDefinitionId =
        iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let definition =
        AssetDefinition::numeric(asset.clone(), "coin", AssetBalancePolicy::Global, None)
            .build(&AccountId::new(key(2)));
    let mut value = encode(&definition).unwrap();
    *at(&mut value, "owned_by").unwrap() = Value::String(old(&single(2)));
    *at(&mut value, "total_quantity").unwrap() = Value::String("7".to_owned());
    table(&mut w, "asset_definitions", "blocks").insert(asset.to_string(), value);
    table(&mut w, "assets", "blocks").insert(
        format!("{asset}#{}", old(&policy())),
        Value::String("7".to_owned()),
    );
    table(&mut w, "accounts", "blocks").insert(old(&single(6)), details(None));
    table(&mut w, "accounts", "revert").insert(old(&single(6)), Value::Null);
    let mapping = convert(&mut w, &escrow).unwrap();
    let target = mapping[&old(&policy())].to_string();
    let converted = table(&mut w, "account_controllers", "blocks");
    assert_eq!(converted.len(), 3);
    assert_eq!(converted[&target], encode(&policy()).unwrap());
    assert!(!converted.contains_key(&escrow.to_string()));
    assert_eq!(
        table(&mut w, "account_controllers", "revert").get(&AccountId::new(key(6)).to_string()),
        Some(&Value::Null)
    );
    assert_eq!(
        table(&mut w, "assets", "blocks")[&format!("{asset}#{target}")],
        Value::String("7".to_owned())
    );
    assert_eq!(
        bucket(
            &mapping,
            &format!("{asset}#{}#dataspace:7", old(&single(2)))
        )
        .unwrap(),
        format!("{asset}#{}#dataspace:7", AccountId::new(key(2)))
    );
    assert!(
        bucket(
            &mapping,
            &format!("{asset}#{}#dataspace:07", old(&single(2)))
        )
        .is_err()
    );
    assert_eq!(table(&mut w, "account_aliases", "blocks").len(), 2);
    for item in table(&mut w, "account_rekey_records", "blocks").values() {
        assert!(obj(item).unwrap().get("active_signatory").is_none());
        assert_eq!(
            text(get(item, "active_account_id").unwrap()).unwrap(),
            target
        );
    }
}
#[test]
fn subject_comes_from_contract_address_and_cannot_sign() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let address: ContractAddress = "irohac1qyqqqqqqqqqqqqzdxunrxtm4v9a3nf9lfu7vy4w4y4rwlhcqard2w"
        .parse()
        .unwrap();
    let retired = original(
        &PredecessorDerivation::ContractSubject(address.clone())
            .retired_id(domains::CONTRACT_SUBJECT),
    );
    let control = ContractLifecycleControlV1::direct(AccountId::new(key(2)));
    let mut value = encode(&control).unwrap();
    *at(
        at(at(&mut value, "origin").unwrap(), "value").unwrap(),
        "deployer",
    )
    .unwrap() = Value::String(old(&single(2)));
    *at(at(&mut value, "owner").unwrap(), "value").unwrap() = Value::String(old(&single(2)));
    table(&mut w, "accounts", "blocks").insert(retired.clone(), details(None));
    let binding = row(&[
        ("subject", Value::String(retired.clone())),
        ("lifecycle", value),
    ]);
    table(&mut w, "contract_subject_bindings", "blocks").insert(address.to_string(), binding);
    let mut broken = w.clone();
    *at(
        table(&mut broken, "contract_subject_bindings", "blocks")
            .values_mut()
            .next()
            .unwrap(),
        "subject",
    )
    .unwrap() = Value::String(old(&single(2)));
    assert_eq!(convert(&mut broken, &escrow).unwrap_err(), 118);
    // Whoever published the contract may have left since. Its owner may not.
    let departed = |field: &str, inner: &str| {
        let mut changed = w.clone();
        let rows = table(&mut changed, "contract_subject_bindings", "blocks");
        let lifecycle = at(rows.values_mut().next().unwrap(), "lifecycle").unwrap();
        let slot = at(at(lifecycle, field).unwrap(), "value").unwrap();
        *(if inner.is_empty() {
            slot
        } else {
            at(slot, inner).unwrap()
        }) = Value::String(old(&single(8)));
        convert(&mut changed, &escrow).map(|_| {
            let rows = table(&mut changed, "contract_subject_bindings", "blocks");
            json::to_json(&rows[&address.to_string()]).unwrap()
        })
    };
    let published = departed("origin", "deployer").unwrap();
    assert!(published.contains(&AccountId::new(key(8)).to_string()));
    assert_eq!(departed("owner", ""), Err(104));
    let mapping = convert(&mut w, &escrow).unwrap();
    assert_eq!(mapping[&retired], address.subject_id());
    assert!(
        !table(&mut w, "account_controllers", "blocks")
            .contains_key(&address.subject_id().to_string())
    );
    assert_eq!(
        get(
            &table(&mut w, "contract_subject_bindings", "blocks")[&address.to_string()],
            "lifecycle"
        )
        .unwrap(),
        &encode(&control).unwrap()
    );
}

#[test]
fn recovery_history_carries_signers_and_prior_subjects() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let a = label("primary");
    let k = json::to_json(&a).unwrap();
    let original = table(&mut w, "account_rekey_records", "blocks")
        .get_mut(&k)
        .unwrap();
    *at(original, "previous_account_ids").unwrap() =
        Value::Array(vec![Value::String(old(&single(4)))]);
    *at(original, "previous_signatories").unwrap() = encode(&vec![key(4)]).unwrap();
    *at(original, "transition_provenance").unwrap() = encode(&vec![
        iroha_data_model::account::rekey::AccountRekeyTransitionProvenance::AccountIdRekey,
    ])
    .unwrap();
    let guardian = AccountId::new(key(2));
    let policy = AccountRecoveryPolicy::new(
        vec![RecoveryGuardian::new(guardian.clone(), 1)],
        1,
        std::num::NonZeroU64::MIN,
    )
    .unwrap();
    let req = AccountRecoveryRequest::new(
        a,
        std::num::NonZeroU64::MIN,
        AccountId::new(key(4)),
        single(7),
        guardian,
        1,
    );
    let mut stored_policy = encode(&policy).unwrap();
    let Value::Array(guardians) = at(&mut stored_policy, "guardians").unwrap() else {
        panic!()
    };
    *at(&mut guardians[0], "account").unwrap() = Value::String(old(&single(2)));
    let mut stored_request = encode(&req).unwrap();
    *at(&mut stored_request, "active_account_id_at_proposal").unwrap() =
        Value::String(old(&single(4)));
    *at(&mut stored_request, "proposed_by").unwrap() = Value::String(old(&single(2)));
    table(&mut w, "account_recovery_policies", "blocks").insert(k.clone(), stored_policy);
    table(&mut w, "account_recovery_requests", "blocks").insert(k.clone(), stored_request);
    let before = w.clone();
    convert(&mut w, &escrow).unwrap();
    assert_eq!(
        table(&mut w, "account_recovery_requests", "blocks")[&k],
        encode(&req).unwrap()
    );
    assert_eq!(
        table(&mut w, "account_recovery_policies", "blocks")[&k],
        encode(&policy).unwrap()
    );
    assert!(
        table(&mut w, "account_controllers", "blocks")
            .contains_key(&AccountId::new(key(4)).to_string())
    );
    w = before;
    *at(
        table(&mut w, "account_rekey_records", "blocks")
            .get_mut(&k)
            .unwrap(),
        "previous_signatories",
    )
    .unwrap() = Value::Array(vec![]);
    let changed = w.clone();
    assert_eq!(convert(&mut w, &escrow).unwrap_err(), 130);
    assert_eq!(w, changed);
}

/// The shapes are those of the old release, 5434cdcc41. `FinalizeAccountRecovery` (`isi/account.rs`
/// 771 to 868) closes the open proposals and keeps their IDs in the request. Then
/// `rekey_account_id` (`isi/multisig.rs` 478 to 1023) moves the account row with its details and
/// the balances, and repoints the aliases and their histories. The request stays, finalized.
/// Sponsor rows are not moved: they still name the former ID.
#[test]
fn a_finalized_multisig_recovery_passes_the_identities_the_comparison_and_the_sponsor_rows() {
    use super::super::{ledger, owners, reconstruct::parts};
    use iroha_data_model::nexus::{
        FeeSponsorBeneficiaryEpochBudgetWindow, FeeSponsorBudgetCounter,
        FeeSponsorBudgetCounterKey, FeeSponsorBudgetWindow, FeeSponsorProgramId,
    };
    use json::JsonKeyCodec as _;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let before = policy();
    let member = MultisigMember::new(key(7), 1).unwrap();
    let after = AccountController::multisig(MultisigPolicy::new(1, vec![member]).unwrap());
    let [former, current] = [&before, &after].map(|c| c.account_id().unwrap());

    let accounts = table(&mut w, "accounts", "blocks");
    let row = accounts.remove(&old(&before)).unwrap();
    accounts.insert(old(&after), row);
    for name in ["primary", "secondary"] {
        let alias = label(name);
        let k = json::to_json(&alias).unwrap();
        table(&mut w, "account_aliases", "blocks").insert(k.clone(), Value::String(old(&after)));
        let mut history = record(&alias, &after);
        *at(&mut history, "previous_account_ids").unwrap() =
            Value::Array(vec![Value::String(old(&before))]);
        // The signers of a multisig account are in no list, before and after.
        *at(&mut history, "transition_provenance").unwrap() = encode(&vec![
            iroha_data_model::account::rekey::AccountRekeyTransitionProvenance::AccountIdRekey,
        ])
        .unwrap();
        table(&mut w, "account_rekey_records", "blocks").insert(k, history);
    }
    let asset: AssetDefinitionId =
        iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let definition =
        AssetDefinition::numeric(asset.clone(), "coin", AssetBalancePolicy::Global, None)
            .build(&AccountId::new(key(2)));
    let mut definition = encode(&definition).unwrap();
    *at(&mut definition, "owned_by").unwrap() = Value::String(old(&single(2)));
    *at(&mut definition, "total_quantity").unwrap() = Value::String("7".to_owned());
    table(&mut w, "asset_definitions", "blocks").insert(asset.to_string(), definition);
    table(&mut w, "assets", "blocks").insert(
        format!("{asset}#{}", old(&after)),
        Value::String("7".to_owned()),
    );

    let guardian = AccountId::new(key(2));
    let mut request = AccountRecoveryRequest::new(
        label("primary"),
        std::num::NonZeroU64::MIN,
        former.clone(),
        after.clone(),
        guardian.clone(),
        1,
    );
    request.approve(&guardian);
    request.invalidated_multisig_proposal_ids = vec![[7; 32], [9; 32]];
    request.finalize();
    let mut r = encode(&request).unwrap();
    *at(&mut r, "active_account_id_at_proposal").unwrap() = Value::String(old(&before));
    *at(&mut r, "proposed_by").unwrap() = Value::String(old(&single(2)));
    *at(&mut r, "approvals").unwrap() = Value::Array(vec![Value::String(old(&single(2)))]);
    let k = json::to_json(&label("primary")).unwrap();
    table(&mut w, "account_recovery_requests", "blocks").insert(k.clone(), r);

    let source = json::to_json(&w).unwrap();
    let mapping = convert(&mut w, &escrow).unwrap();
    assert_eq!(mapping[&old(&before)], former);
    assert_eq!(mapping[&old(&after)], current);
    assert_eq!(
        table(&mut w, "account_recovery_requests", "blocks")[&k],
        encode(&request).unwrap()
    );
    let history: AccountRekeyRecord =
        parse(&table(&mut w, "account_rekey_records", "blocks")[&k], 0).unwrap();
    assert_eq!(history.active_account_id, current);
    assert_eq!(history.previous_account_ids, [former.clone()]);
    // The former ID is no account, but its controller stays known.
    let accounts = table(&mut w, "accounts", "blocks");
    assert!(accounts.contains_key(&current.to_string()));
    assert!(!accounts.contains_key(&former.to_string()));
    let controllers = table(&mut w, "account_controllers", "blocks");
    assert_eq!(controllers[&former.to_string()], encode(&before).unwrap());
    assert_eq!(controllers[&current.to_string()], encode(&after).unwrap());

    // The comparison by other code accepts it too, and it does not count the former ID.
    let target = json::to_json(&w).unwrap();
    let mut addresses: BTreeMap<String, String> = mapping
        .iter()
        .map(|(old, id)| (old.clone(), id.to_string()))
        .collect();
    let compared = ledger::verify(
        &parts(&source).unwrap(),
        &parts(&target).unwrap(),
        &addresses,
    )
    .unwrap();
    assert_eq!(compared.accounts, 3);
    assert_eq!(compared.multisig_accounts, 1);
    assert_eq!(compared.histories, 2);
    assert_eq!(compared.balances, 1);

    // A sponsor counter still names the former ID, and only the history makes that ID known.
    let counter = FeeSponsorBudgetCounter {
        key: FeeSponsorBudgetCounterKey {
            program_id: FeeSponsorProgramId::new(guardian.clone(), "app".parse().unwrap()),
            asset_definition_id: asset,
            window: FeeSponsorBudgetWindow::BeneficiaryEpoch(
                FeeSponsorBeneficiaryEpochBudgetWindow {
                    epoch: 3,
                    beneficiary: former.clone(),
                },
            ),
        },
        spent: "1".parse().unwrap(),
    };
    let mut expected = String::from(r#"{"revert":{},"blocks":{"#);
    counter.key.encode_json_key(&mut expected);
    expected.push(':');
    expected.push_str(&json::to_json(&counter).unwrap());
    expected.push_str("}}");
    let raw = expected
        .replace(&former.to_string(), &old(&before))
        .replace(&guardian.to_string(), &old(&single(2)));
    assert_ne!(raw, expected);
    let table = "fee_sponsor_budget_counters";
    let converted = owners::convert(table, &raw, &addresses);
    assert_eq!(converted.as_ref(), Ok(&expected));
    // Without the history the old literal alone gives the same ID (ruling 28). An alias that
    // expired takes the history away, and that must not stop the cut.
    addresses.remove(&old(&before));
    assert_eq!(owners::convert(table, &raw, &addresses), Ok(expected));
}

/// The old release checks only the weights of a recovery policy, not whether a guardian exists.
/// A guardian can also remove itself after its vote.
#[test]
fn a_guardian_that_is_no_account_keeps_its_place_and_its_votes() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let [present, gone] = [2, 8].map(|n| AccountId::new(key(n)));
    let policy = AccountRecoveryPolicy::new(
        vec![
            RecoveryGuardian::new(gone.clone(), 1),
            RecoveryGuardian::new(present.clone(), 2),
        ],
        3,
        std::num::NonZeroU64::MIN,
    )
    .unwrap();
    let mut request = AccountRecoveryRequest::new(
        label("primary"),
        std::num::NonZeroU64::MIN,
        self::policy().account_id().unwrap(),
        single(7),
        gone.clone(),
        1,
    );
    request.approve(&gone);
    request.approve(&present);
    let old_text = |row: &Value| {
        let mut text = json::to_json(row).unwrap();
        for who in [single(2), single(8), self::policy()] {
            text = text.replace(&who.account_id().unwrap().to_string(), &old(&who));
        }
        json::from_str::<Value>(&text).unwrap()
    };
    let k = json::to_json(&label("primary")).unwrap();
    let [policy, request] = [encode(&policy).unwrap(), encode(&request).unwrap()];
    for (name, new) in [
        ("account_recovery_policies", &policy),
        ("account_recovery_requests", &request),
    ] {
        assert_ne!(&old_text(new), new);
        table(&mut w, name, "blocks").insert(k.clone(), old_text(new));
    }
    let mapping = convert(&mut w, &escrow).unwrap();
    assert_eq!(
        table(&mut w, "account_recovery_policies", "blocks")[&k],
        policy
    );
    assert_eq!(
        table(&mut w, "account_recovery_requests", "blocks")[&k],
        request
    );
    // The rows name it. It is no account and gets no controller.
    assert!(!mapping.contains_key(&old(&single(8))));
    for name in ["accounts", "account_controllers"] {
        assert!(!table(&mut w, name, "blocks").contains_key(&gone.to_string()));
    }
}

#[test]
fn predecessor_and_current_reserve_account_frames_are_distinct() {
    let domain = domains::LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY;
    let also = domains::LOCALNET_STREAM_TOKEN_RESERVE_TREASURY;
    let operations = single(3);
    let mut ids = BTreeSet::from([predecessor_id_bytes(&operations).unwrap()]);
    let bytes = norito::encode_canonical(&EmbeddedAccount(operations)).unwrap();
    let custody = PredecessorDerivation::NonSigningKey(vec![bytes]);
    let first = custody.retired_id(domain);
    ids.insert(first.clone());
    let current = norito::encode_canonical(&AccountId::new(key(3))).unwrap();
    let converted = |ids: &BTreeSet<Vec<u8>>, retired: &[u8]| {
        let mut map = AdoptionRekey::new();
        reserve(&mut map, ids).unwrap();
        AccountId::from_id_bytes(map.rekey(retired).unwrap())
    };
    let expected = AccountId::protocol(domain, &[&current]);
    // Anybody could register one of the two addresses, and nobody can remove it.
    assert_eq!(converted(&ids, &first), expected);
    let second = custody.retired_id(also);
    ids.insert(second.clone());
    assert_eq!(converted(&ids, &first), expected);
    assert_eq!(
        converted(&ids, &second),
        AccountId::protocol(also, &[&current])
    );
}

#[test]
fn an_undo_row_with_another_member_is_refused_by_its_own_number() {
    let whole = wrapped(Value::Null);
    assert_eq!(unwrapped("revert", &whole), Ok(&Value::Null));
    assert_eq!(unwrapped("blocks", &whole), Ok(&whole));
    let more = row(&[("value", Value::Null), ("other", Value::Null)]);
    assert_eq!(unwrapped("revert", &more), Err(178));
    assert_eq!(unwrapped("blocks", &more), Ok(&more));
}

#[test]
fn present_undo_is_wrapped_and_retains_prior_controller() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let owner = old(&single(11));
    let id = AccountId::new(key(11)).to_string();
    let prior = wrapped(details(None));
    table(&mut w, "accounts", "revert").insert(owner.clone(), prior.clone());
    let mut malformed = w.clone();
    table(&mut malformed, "accounts", "revert").insert(owner, details(None));
    assert!(convert(&mut malformed, &escrow).is_err());
    convert(&mut w, &escrow).unwrap();
    assert_eq!(table(&mut w, "accounts", "revert")[&id], prior);
    assert_eq!(
        table(&mut w, "account_controllers", "revert")[&id],
        wrapped(encode(&single(11)).unwrap())
    );
    assert!(!table(&mut w, "account_controllers", "blocks").contains_key(&id));
}

#[test]
fn controllers_survive_native_storage_order_for_single_and_weighted_keys() {
    use iroha_core::state::taira_successor::encoding::owner_table;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    table(&mut w, "accounts", "revert").insert(old(&single(17)), wrapped(details(None)));
    convert(&mut w, &escrow).unwrap();
    let expected = get(&w, "account_controllers").unwrap();
    let raw = json::to_json_bounded(expected, 1 << 20).unwrap();
    let canonical = owner_table("account_controllers", &raw).unwrap();
    assert_eq!(
        owner_table("account_controllers", &canonical).unwrap(),
        canonical
    );
    let current: Value = json::from_str(&canonical).unwrap();
    assert_eq!(&current, expected);
    for image in ["blocks", "revert"] {
        for (literal, entry) in obj(get(&current, image).unwrap()).unwrap() {
            let entry = unwrapped(image, entry).unwrap();
            let c: AccountController = parse(entry, 121).unwrap();
            assert_eq!(c.account_id().unwrap().to_string(), *literal);
        }
    }
}

/// Both snapshot and handoff directories are owner-only from the start.
fn address_folder() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.prefix("address-table-").tempdir().unwrap()
}

fn address_command(
    source: &std::path::Path,
    genesis: Option<&[u8]>,
) -> fn(&[String]) -> crate::Result<()> {
    use super::super::address_table;
    let Some(bytes) = genesis else {
        return address_table::write_fixture;
    };
    iroha_fs::PrivateDirectory::open(source)
        .unwrap()
        .write_atomic("1.norito", bytes, iroha_fs::PublishMode::CreateNew)
        .unwrap();
    address_table::run
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn both_address_tables_use_the_authenticated_genesis_beside_the_snapshot() {
    let genesis = crate::archive_fixture::proof(1);
    check_address_classes(Some(genesis));
    check_listed_addresses(Some(genesis));
}

#[test]
fn the_address_table_names_every_account_once_with_its_class() {
    check_address_classes(None);
}

fn check_address_classes(genesis: Option<&[u8]>) {
    use super::super::address_table;
    use sha2::{Digest as _, Sha256};
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let expected = BTreeMap::from([
        (
            old(&single(2)),
            (AccountId::new(key(2)).to_string(), "single"),
        ),
        (
            old(&policy()),
            (policy().account_id().unwrap().to_string(), "multisig"),
        ),
        (
            table(&mut w, "accounts", "blocks")
                .keys()
                .find(|literal| **literal != old(&single(2)) && **literal != old(&policy()))
                .unwrap()
                .clone(),
            (escrow.to_string(), "protocol"),
        ),
    ]);
    let bytes = json::to_json(&row(&[("world", w)])).unwrap().into_bytes();
    let pin = hex::encode(Sha256::digest(&bytes));
    let source = address_folder();
    let target = address_folder();
    let snapshot = source.path().canonicalize().unwrap().join("state.json");
    let output = target.path().canonicalize().unwrap().join("table");
    std::fs::write(&snapshot, bytes).unwrap();
    let args = |pin: &str| {
        [
            snapshot.to_str().unwrap().to_owned(),
            pin.to_owned(),
            output.to_str().unwrap().to_owned(),
        ]
    };
    // Another pin stops before anything is written.
    assert_eq!(
        address_table::run(&args(&"0".repeat(64)))
            .unwrap_err()
            .to_string(),
        "the State snapshot differs from its independent pin"
    );
    assert!(!output.exists());
    // A correct snapshot pin alone cannot authorize the command.
    assert!(address_table::run(&args(&pin)).is_err());
    assert!(!output.exists());
    let run = address_command(snapshot.parent().unwrap(), genesis);
    run(&args(&pin)).unwrap();
    let text = std::fs::read_to_string(output.join("addresses.tsv")).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "old\tnew\tclass");
    let found: BTreeMap<_, _> = lines[1..]
        .iter()
        .map(|line| {
            let cells: Vec<_> = line.split('\t').collect();
            assert_eq!(cells.len(), 3);
            (cells[0].to_owned(), (cells[1].to_owned(), cells[2]))
        })
        .collect();
    assert_eq!(lines.len(), 1 + expected.len());
    assert_eq!(found, expected);
    // An existing table is never replaced.
    assert!(run(&args(&pin)).is_err());
}

#[test]
fn the_address_table_takes_listed_accounts_and_keeps_every_state_row() {
    check_listed_addresses(None);
}

fn check_listed_addresses(genesis: Option<&[u8]>) {
    use sha2::{Digest as _, Sha256};
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (w, _) = fixture();
    let bytes = json::to_json(&row(&[("world", w)])).unwrap().into_bytes();
    let pin = hex::encode(Sha256::digest(&bytes));
    let source = address_folder();
    let target = address_folder();
    let source = source.path().canonicalize().unwrap();
    let target = target.path().canonicalize().unwrap();
    let run = address_command(&source, genesis);
    let snapshot = source.join("state.json");
    std::fs::write(&snapshot, bytes).unwrap();
    let table = |name: &str, lists: &[String]| {
        let output = target.join(name);
        let mut args: Vec<_> = [&snapshot, &output]
            .map(|path| path.to_str().unwrap().to_owned())
            .into();
        args.insert(1, pin.clone());
        args.extend_from_slice(lists);
        run(&args)
            .ok()
            .map(|()| std::fs::read_to_string(output.join("addresses.tsv")).unwrap())
    };
    let list = |name: &str, text: String| {
        let path = source.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    };
    // The bond escrow of the profile looks like an ordinary key, but nobody can sign for it.
    let fields = vec![
        b"sora-nexus-v1".to_vec(),
        b"gov.bond_escrow_account".to_vec(),
    ];
    let domain = domains::PROFILE_KEYLESS_ROLE;
    let custody = PredecessorDerivation::NonSigningKey(fields.clone()).retired_id(domain);
    let custody_id = AccountId::protocol(domain, &[&fields[0], &fields[1]]);
    let unknown = old(&single(9));
    let first = list("1", format!("{unknown}\n{}\n", old(&single(2))));
    let second = list("2", format!("{unknown}\n{}\n", original(&custody)));

    let state = table("state", &[]).unwrap();
    let all = table("all", &[first.clone(), second]).unwrap();
    let rows = |table: &str| -> BTreeSet<String> { table.lines().map(str::to_owned).collect() };
    let added: BTreeSet<_> = rows(&all).difference(&rows(&state)).cloned().collect();
    assert!(rows(&state).is_subset(&rows(&all)));
    assert_eq!(
        added,
        BTreeSet::from([
            format!("{unknown}\t{}\tsingle", AccountId::new(key(9))),
            format!("{}\t{custody_id}\tprotocol", original(&custody)),
        ])
    );
    // The same two stand in a file of their own, with the lists that name them.
    let beside = std::fs::read_to_string(target.join("all").join("not-in-state.tsv")).unwrap();
    assert_eq!(
        rows(&beside),
        BTreeSet::from([
            "old\tnew\tclass\tlists".to_owned(),
            format!("{unknown}\t{}\tsingle\t1,2", AccountId::new(key(9))),
            format!("{}\t{custody_id}\tprotocol\t2", original(&custody)),
        ])
    );
    assert!(!target.join("state").join("not-in-state.tsv").exists());
    let mut damaged = unknown.clone();
    damaged.pop();
    // An address of this release, a damaged one and an empty line are no old addresses.
    for (name, wrong) in [
        ("new", AccountId::new(key(9)).to_string()),
        ("damaged", damaged),
        ("empty", String::new()),
    ] {
        let wrong = list(name, format!("{unknown}\n{wrong}\n"));
        assert!(table(name, &[first.clone(), wrong]).is_none(), "{name}");
        assert!(!target.join(name).exists());
    }
}

/// One row of each kind that owns a custody account, with only the members that name it. Each
/// comes with the ID that the new release itself gives to that custody.
fn custody_rows() -> Vec<(&'static str, String, Value, AccountId)> {
    use iroha_core::smartcontracts::isi::{escrow, nft_custody, vpn};
    use iroha_data_model::{NetworkId, bond, escrow::EscrowId, game};
    let key_text = |hash: &Hash| json::from_str::<String>(&json::to_json(hash).unwrap()).unwrap();
    let network: NetworkId = json::from_value(Value::String(key_text(
        &Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).unwrap(),
    )))
    .unwrap();
    let asset = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let [first, second, third] = [b"escrow", b"seat_1", b"heldby"].map(Hash::new);
    let nft: NftId = "car$arena.universal".parse().unwrap();
    let purpose = NftCustodyPurposeV1::GameWager;
    let purpose_bytes = {
        use norito::codec::Encode as _;
        [purpose.encode(), nft.encode()]
    };
    let taira = TAIRA_NETWORK_ID_V1.to_vec();
    let bytes = |hash: &Hash| <[u8; Hash::LENGTH]>::from(*hash).to_vec();
    let literal = asset.to_string().into_bytes();
    let retired = |domain, fields: Vec<Vec<u8>>| {
        original(&PredecessorDerivation::NonSigningKey(fields).retired_id(domain))
    };
    let definition = || ("asset_definition", encode(&asset).unwrap());
    let place = || ("network_id", encode(&network).unwrap());
    let held = |name, text: &str| (name, Value::String(text.to_owned()));
    let [locked, leased, vault, wager, table] = [
        retired(
            domains::ESCROW_CUSTODY,
            vec![taira.clone(), bytes(&first), literal.clone()],
        ),
        retired(
            domains::VPN_LEASE_CUSTODY,
            vec![taira.clone(), vec![7; 32], literal.clone()],
        ),
        retired(domains::BOND_VAULT, vec![asset.aid_bytes().to_vec()]),
        retired(
            domains::NFT_CUSTODY,
            [vec![taira.clone(), bytes(&third)], purpose_bytes.into()].concat(),
        ),
        retired(
            domains::GAME_CUSTODY,
            vec![taira.clone(), bytes(&second), literal.clone()],
        ),
    ];
    vec![
        (
            "asset_escrows",
            key_text(&first),
            row(&[definition(), held("custody", &locked)]),
            escrow::escrow_custody_account_id(&network, &EscrowId::new(first), &asset),
        ),
        (
            "vpn_leases",
            "07".repeat(32),
            row(&[definition(), held("custody_account_id", &leased)]),
            vpn::vpn_lease_custody_account_id(&network, &[7; 32], &asset),
        ),
        (
            "bonds",
            asset.to_string(),
            row(&[held("vault", &vault)]),
            bond::bond_vault_account_id(&asset),
        ),
        (
            "nft_custody_records",
            wager.clone(),
            row(&[
                place(),
                held("custody", &wager),
                ("purpose", encode(&purpose).unwrap()),
                ("nft_id", encode(&nft).unwrap()),
                ("reservation_id", encode(&third).unwrap()),
            ]),
            nft_custody::nft_custody_account_v1(&network, &third, purpose, &nft),
        ),
        (
            "game_sessions",
            key_text(&second),
            row(&[place(), definition(), held("custody", &table)]),
            game::game_custody_account_v1(&network, &second, &asset),
        ),
    ]
}

#[test]
fn every_custody_account_gets_the_id_of_its_kind_in_both_images() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for image in ["blocks", "revert"] {
        let (mut w, escrow) = fixture();
        let mut expected = Vec::new();
        for (name, key, held, new) in custody_rows() {
            let member = CUSTODY.iter().find(|rule| rule.0 == name).unwrap().1;
            let old = text(get(&held, member).unwrap()).unwrap().to_owned();
            // The account of the custody is in the ledger, as the old release leaves it.
            table(&mut w, "accounts", "blocks").insert(old.clone(), details(None));
            let held = if image == "revert" {
                wrapped(held)
            } else {
                held
            };
            table(&mut w, name, image).insert(key, held);
            expected.push((old, new));
        }
        let mapping = convert(&mut w, &escrow).unwrap();
        for (old, new) in expected {
            assert_eq!(new.class(), AccountClass::Protocol);
            assert_eq!(mapping[&old], new);
            assert!(table(&mut w, "accounts", "blocks").contains_key(&new.to_string()));
            // Nobody can sign for it.
            assert!(!table(&mut w, "account_controllers", "blocks").contains_key(&new.to_string()));
        }
    }
}

#[test]
fn a_custody_that_does_not_follow_its_rule_is_refused() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for (name, key, held, _) in custody_rows() {
        let refused = |key: &str, held: Value| {
            let (mut w, escrow) = fixture();
            table(&mut w, name, "blocks").insert(key.to_owned(), held);
            convert(&mut w, &escrow).unwrap_err()
        };
        let member = CUSTODY.iter().find(|rule| rule.0 == name).unwrap().1;
        // An ordinary account can never be written in as a custody.
        let mut ordinary = held.clone();
        *at(&mut ordinary, member).unwrap() = Value::String(old(&single(2)));
        let place = if name == "nft_custody_records" {
            old(&single(2))
        } else {
            key.clone()
        };
        assert_eq!(refused(&place, ordinary), 114, "{name}");
        assert_eq!(refused("", held.clone()), 176, "{name}");
        if get(&held, "network_id").is_ok() {
            let mut elsewhere = held.clone();
            *at(&mut elsewhere, "network_id").unwrap() = encode(&Hash::new(b"other")).unwrap();
            assert_eq!(refused(&key, elsewhere), 177, "{name}");
        }
    }
}

#[test]
fn a_named_protocol_account_never_becomes_an_ordinary_one() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let domain = domains::PROFILE_KEYLESS_ROLE;
    let fields = [
        b"sora-nexus-v1".to_vec(),
        b"gov.slash_receiver_account".to_vec(),
    ];
    let retired =
        original(&PredecessorDerivation::NonSigningKey(fields.to_vec()).retired_id(domain));
    let protocol = AccountId::protocol(domain, &[&fields[0], &fields[1]]);
    assert_eq!(unlisted(&retired).unwrap(), protocol);
    assert_eq!(unlisted(&old(&single(8))).unwrap(), AccountId::new(key(8)));
    assert_eq!(
        unlisted(&old(&policy())).unwrap(),
        policy().account_id().unwrap()
    );
    assert_eq!(unlisted(&protocol.to_string()), Err(105));
    // A guardian can be such an account: any account may name it.
    let (mut w, escrow) = fixture();
    let k = json::to_json(&label("primary")).unwrap();
    let guardians = AccountRecoveryPolicy::new(
        vec![RecoveryGuardian::new(protocol.clone(), 1)],
        1,
        std::num::NonZeroU64::MIN,
    )
    .unwrap();
    let expected = encode(&guardians).unwrap();
    let text = json::to_json(&expected).unwrap();
    let before = json::from_str(&text.replace(&protocol.to_string(), &retired)).unwrap();
    assert_ne!(before, expected);
    table(&mut w, "account_recovery_policies", "blocks").insert(k.clone(), before);
    convert(&mut w, &escrow).unwrap();
    assert_eq!(
        table(&mut w, "account_recovery_policies", "blocks")[&k],
        expected
    );
}

/// Every movement of the asset reads this map. The other metadata of the owner stays.
#[test]
fn the_usage_policy_of_an_asset_names_its_accounts_by_their_new_ids() {
    use iroha_data_model::asset::{
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY as POLICY, AssetIssuerUsagePolicyV1,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    let asset = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let definition =
        AssetDefinition::numeric(asset.clone(), "coin", AssetBalancePolicy::Global, None)
            .build(&AccountId::new(key(2)));
    let mut value = encode(&definition).unwrap();
    *at(&mut value, "owned_by").unwrap() = Value::String(old(&single(2)));
    // One account of the State, one that nobody registered, and an account with several keys.
    let bound = [single(2), single(9), policy()];
    let binding = row(&[
        ("allowed_domains", Value::Array(Vec::new())),
        ("allowed_dataspaces", Value::Array(Vec::new())),
    ]);
    let bindings: Map = bound
        .iter()
        .map(|account| (old(account), binding.clone()))
        .collect();
    let metadata = obj_mut(at(&mut value, "metadata").unwrap()).unwrap();
    metadata.insert(
        POLICY.to_owned(),
        row(&[
            ("require_subject_binding", Value::Bool(true)),
            ("subject_bindings", Value::Object(bindings)),
        ]),
    );
    metadata.insert("contact".to_owned(), Value::String(old(&single(2))));
    table(&mut w, "asset_definitions", "blocks").insert(asset.to_string(), value.clone());
    table(&mut w, "asset_definitions", "revert").insert(asset.to_string(), wrapped(value));
    convert(&mut w, &escrow).unwrap();
    let now = table(&mut w, "asset_definitions", "blocks")[&asset.to_string()].clone();
    let before = table(&mut w, "asset_definitions", "revert")[&asset.to_string()].clone();
    assert_eq!(before, wrapped(now.clone()));
    let metadata = get(&now, "metadata").unwrap();
    let policy: AssetIssuerUsagePolicyV1 = parse(get(metadata, POLICY).unwrap(), 0).unwrap();
    let named: Vec<_> = policy.subject_bindings.keys().cloned().collect();
    let mut expected = bound.map(|account| account.account_id().unwrap()).to_vec();
    expected.sort();
    assert_eq!(named, expected);
    let words = get(metadata, "contact").unwrap();
    assert_eq!(words, &Value::String(old(&single(2))));
}

#[test]
fn account_projection_refuses_escrow_derived_from_a_different_authority() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, _) = fixture();
    let seed = key(81).to_string().into_bytes();
    let other = AccountId::protocol(domains::LOCALNET_GAS_CUSTODY, &[&seed]);
    assert_eq!(convert(&mut w, &other).unwrap_err(), 113);
}
