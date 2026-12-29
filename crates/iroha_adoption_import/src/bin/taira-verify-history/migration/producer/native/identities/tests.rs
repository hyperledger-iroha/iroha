//! Fixtures carry only synthetic identities, including the genesis authority.
use super::super::synthetic_authority;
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
    let seed = synthetic_authority().to_string().into_bytes();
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
    let mapping = convert(&mut w, &escrow, &synthetic_authority()).unwrap();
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
    assert_eq!(
        convert(&mut broken, &escrow, &synthetic_authority()).unwrap_err(),
        118
    );
    let mapping = convert(&mut w, &escrow, &synthetic_authority()).unwrap();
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
    convert(&mut w, &escrow, &synthetic_authority()).unwrap();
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
    assert_eq!(
        convert(&mut w, &escrow, &synthetic_authority()).unwrap_err(),
        130
    );
    assert_eq!(w, changed);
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
    assert_eq!(reserve(&mut AdoptionRekey::new(), &ids), Err(112));
    ids.insert(custody.retired_id(also));
    let mut map = AdoptionRekey::new();
    reserve(&mut map, &ids).unwrap();
    let current = norito::encode_canonical(&AccountId::new(key(3))).unwrap();
    assert_eq!(
        AccountId::from_id_bytes(map.rekey(&first).unwrap()),
        AccountId::protocol(domain, &[&current])
    );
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
    assert!(convert(&mut malformed, &escrow, &synthetic_authority()).is_err());
    convert(&mut w, &escrow, &synthetic_authority()).unwrap();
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
    convert(&mut w, &escrow, &synthetic_authority()).unwrap();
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

#[test]
fn account_projection_refuses_escrow_derived_from_a_different_authority() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut w, escrow) = fixture();
    assert_eq!(convert(&mut w, &escrow, &key(81)).unwrap_err(), 113);
}
