//! A small ledger in both images: one signer, one multisig account, one protocol account, one
//! shared definition and one alias whose account had another ID before.
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::{
    MultisigMember, MultisigPolicy, protocol_domains::LOCALNET_GAS_CUSTODY,
};
use std::borrow::Cow;

/// Account 2 has a multisig controller. The ID 4 is the former ID of account 2.
fn who(seed: u8) -> AccountController {
    let key = |seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let single = key(seed).public_key().clone();
    if seed != 2 {
        return AccountController::single(single);
    }
    let member = MultisigMember::new(single, 1).unwrap();
    AccountController::multisig(MultisigPolicy::new(1, vec![member]).unwrap())
}
fn old(seed: u8) -> String {
    retired_literal(
        &predecessor_id_bytes(&who(seed)).unwrap(),
        TAIRA_DISCRIMINANT,
    )
    .unwrap()
}
/// Account 9 is the protocol account.
fn new(seed: u8) -> String {
    if seed == 9 {
        return AccountId::protocol(LOCALNET_GAS_CUSTODY, &[b"genesis authority"]).to_string();
    }
    who(seed).account_id().unwrap().to_string()
}
fn addresses() -> Addresses {
    [1, 2, 4, 9].map(|seed| (old(seed), new(seed))).into()
}
fn table(revert: String, blocks: String) -> Cow<'static, str> {
    Cow::Owned(format!(
        r#"{{"revert":{{{revert}}},"blocks":{{{blocks}}}}}"#
    ))
}

fn world(id: fn(u8) -> String) -> Parts<'static> {
    let definition = |supply: u32| {
        format!(
            r#"{{"id":"money","owned_by":"{}","total_quantity":"{supply}"}}"#,
            id(1)
        )
    };
    Parts::from([
        (
            "accounts",
            table(
                // A moved the account of the alias from the ID 4 to the ID 2.
                format!(
                    r#""{}":{{"value":{{"metadata":{{"n":2}}}}}},"{}":null"#,
                    id(4),
                    id(2)
                ),
                [1, 2, 9]
                    .map(|n| format!(r#""{}":{{"metadata":{{"n":{n}}}}}"#, id(n)))
                    .join(","),
            ),
        ),
        (
            "assets",
            table(
                format!(r#""money#{}":{{"value":"6"}}"#, id(1)),
                format!(
                    r#""money#{}":"5","money#{}":"4","money#{}#dataspace:7":"3""#,
                    id(1),
                    id(9),
                    id(2)
                ),
            ),
        ),
        (
            "asset_definitions",
            table(
                format!(r#""money":{{"value":{}}}"#, definition(13)),
                format!(r#""money":{}"#, definition(12)),
            ),
        ),
        (
            "account_aliases",
            table(
                format!(r#""driver":{{"value":"{}"}}"#, id(4)),
                format!(r#""driver":"{}""#, id(2)),
            ),
        ),
    ])
}

/// The history row of the alias `driver`. The old release also stores the signers.
fn history(id: fn(u8) -> String, signers: &str, active: u8, previous: &[u8]) -> String {
    let previous: Vec<_> = previous
        .iter()
        .map(|n| format!(r#""{}""#, id(*n)))
        .collect();
    format!(
        r#"{{"label":"driver","active_account_id":"{}","previous_account_ids":[{}]{signers}}}"#,
        id(active),
        previous.join(",")
    )
}

/// The complete source: A changed the ID of the alias from 4 to 2.
fn source() -> Parts<'static> {
    let mut world = world(old);
    let signers = r#","active_signatory":null,"previous_signatories":[]"#;
    world.insert(
        "account_rekey_records",
        table(
            format!(r#""driver":{{"value":{}}}"#, history(old, signers, 4, &[])),
            format!(r#""driver":{}"#, history(old, signers, 2, &[4])),
        ),
    );
    world
}

fn target() -> Parts<'static> {
    let mut world = world(new);
    world.insert(
        "account_controllers",
        table(
            format!(r#""{}":null"#, new(2)),
            [1, 2, 4].map(controller).join(","),
        ),
    );
    world.insert(
        "account_rekey_records",
        table(
            format!(r#""driver":{{"value":{}}}"#, history(new, "", 4, &[])),
            format!(r#""driver":{}"#, history(new, "", 2, &[4])),
        ),
    );
    world
}

/// One current row of the controller table.
fn controller(seed: u8) -> String {
    format!(r#""{}":{}"#, new(seed), json::to_json(&who(seed)).unwrap())
}

fn check(target: &Parts<'_>) -> Checked<Compared> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    verify(&source(), target, &addresses())
}

fn taira<T>(run: impl FnOnce() -> T) -> T {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    run()
}

#[test]
fn every_account_and_balance_of_both_images_is_compared() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    assert_eq!(
        check(&target()).unwrap(),
        Compared {
            accounts: 3,
            protocol_accounts: 1,
            multisig_accounts: 1,
            histories: 1,
            balances: 3,
            definitions: 1,
            aliases: 1,
        }
    );
}

#[test]
fn one_changed_lost_or_added_row_is_refused() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let undo = format!(r#""money#{}":{{"value":"6"}}"#, new(1));
    for (name, from, to, code) in [
        (
            "accounts",
            r#"{"n":1}"#.to_owned(),
            r#"{"n":3}"#.to_owned(),
            1743,
        ),
        (
            "accounts",
            format!(r#","{}":null"#, new(2)),
            String::new(),
            1743,
        ),
        ("assets", r#":"5""#.to_owned(), r#":"6""#.to_owned(), 1745),
        (
            "assets",
            format!(r#""money#{}":"4","#, new(9)),
            String::new(),
            1745,
        ),
        // The holder of a balance changes, although the sum stays the same.
        (
            "assets",
            format!("money#{}#dataspace:7", new(2)),
            format!("money#{}#dataspace:7", new(1)),
            1745,
        ),
        (
            "assets",
            "dataspace:7".to_owned(),
            "dataspace:8".to_owned(),
            1745,
        ),
        ("assets", undo.clone(), undo.replace('6', "7"), 1745),
        ("assets", undo, String::new(), 1745),
        (
            "asset_definitions",
            r#""12""#.to_owned(),
            r#""13""#.to_owned(),
            1746,
        ),
        ("asset_definitions", new(1), new(2), 1746),
        ("account_aliases", new(2), new(1), 1747),
        ("account_aliases", new(4), new(2), 1747),
        // The history loses or changes a former ID, or names another account.
        (
            "account_rekey_records",
            format!(r#"["{}"]"#, new(4)),
            "[]".to_owned(),
            1748,
        ),
        ("account_rekey_records", new(4), new(1), 1748),
        ("account_rekey_records", new(2), new(1), 1748),
        (
            "account_controllers",
            json::to_json(&who(1)).unwrap(),
            json::to_json(&who(2)).unwrap(),
            1744,
        ),
    ] {
        let mut changed = target();
        let text = changed[name].replacen(&from, &to, 1);
        assert_ne!(text, changed[name], "{name}: {from}");
        changed.insert(name, Cow::Owned(text));
        assert_eq!(check(&changed), Err(code), "{name}: {from}");
    }
    let mut missing = target();
    missing.remove("assets");
    assert_eq!(check(&missing), Err(1740));
}

/// The bindings name accounts, also one that nobody registered and one of the network. The new
/// release reads them at every movement of the asset.
#[test]
fn the_usage_policy_of_a_definition_names_the_same_accounts() {
    const DEFINITIONS: &str = "asset_definitions";
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let with = |mut world: Parts<'static>, names: &[String]| {
        let bindings: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(space, name)| format!(r#""{name}":{{"allowed_dataspaces":[{space}]}}"#))
            .collect();
        // Any other metadata is free text, also an old address in it.
        let policy = format!(
            r#""metadata":{{"note":"{}","iroha:asset_issuer_usage_policy_v1":{{"subject_bindings":{{{}}}}}}},"total_quantity""#,
            old(1),
            bindings.join(",")
        );
        let text = world[DEFINITIONS].replace(r#""total_quantity""#, &policy);
        assert_eq!(text.matches("subject_bindings").count(), 2);
        world.insert(DEFINITIONS, Cow::Owned(text));
        world
    };
    let compare = |before: &[String], after: &[String]| {
        let (source, target) = (with(source(), before), with(target(), after));
        verify(&source, &target, &addresses()).map(drop)
    };
    let mut fixed = network_accounts::fixed().unwrap().into_iter();
    let (network, own) = fixed.next().unwrap();
    let before = [old(1), old(2), old(7), network];
    let after = [new(1), new(2), new(7), own];
    assert_eq!(compare(&before, &after), Ok(()));
    assert_eq!(compare(&before, &before), Err(1746));
    for at in 0..after.len() {
        let mut other = after.clone();
        other[at] = new(6);
        assert_eq!(compare(&before, &other), Err(1746), "binding {at}");
        other.swap(at, (at + 1) % after.len());
        assert_eq!(compare(&before, &other), Err(1746), "binding {at}");
    }
    assert_eq!(compare(&before, &after[1..]), Err(1746));

    // No release can read a policy with this name, so nothing in it moves.
    let words = [old(1), "somebody".to_owned()];
    assert_eq!(compare(&words, &words), Ok(()));
    let moved = [new(1), "somebody".to_owned()];
    assert_eq!(compare(&words, &moved), Err(1746));
}

#[test]
fn a_missing_controller_or_one_for_a_protocol_account_is_refused() {
    taira(|| {
        let with = |undo: &[&str], current: &[u8]| {
            let current: Vec<_> = current.iter().map(|seed| controller(*seed)).collect();
            let mut changed = target();
            changed.insert(
                "account_controllers",
                table(undo.join(","), current.join(",")),
            );
            check(&changed).map(drop)
        };
        let added = format!(r#""{}":null"#, new(2));
        assert_eq!(with(&[&added], &[1, 2, 4]), Ok(()));
        // An account, and the former ID in the history of the alias.
        assert_eq!(with(&[&added], &[1, 4]), Err(1744));
        assert_eq!(with(&[&added], &[1, 2]), Err(1744));
        // A protocol account, and an ID that the source does not name.
        assert_eq!(with(&[&added], &[1, 2, 4, 9]), Err(1744));
        assert_eq!(with(&[&added], &[1, 2, 4, 3]), Err(1744));
        // The undo row of an ID that A added, and one for an ID that A did not touch.
        assert_eq!(with(&[], &[1, 2, 4]), Err(1744));
        let untouched = format!(r#""{}":null"#, new(1));
        assert_eq!(with(&[&added, &untouched], &[1, 2, 4]), Err(1744));
    });
}

/// Undoing A must bring back the controller of an account that A removed.
#[test]
fn the_undo_row_of_a_removed_account_keeps_its_controller() {
    taira(|| {
        // A also removes account 3.
        let removed = |mut world: Parts<'static>, id: String| {
            let accounts = world["accounts"].replacen(
                r#"{"revert":{"#,
                &format!(r#"{{"revert":{{"{id}":{{"value":{{}}}},"#),
                1,
            );
            world.insert("accounts", Cow::Owned(accounts));
            world
        };
        let mut ids = addresses();
        ids.insert(old(3), new(3));
        let source = removed(source(), old(3));
        let mut target = removed(target(), new(3));
        assert_eq!(verify(&source, &target, &ids), Err(1744));
        let undo = |seed: u8| {
            let controller = json::to_json(&who(seed)).unwrap();
            format!(r#""{}":{{"value":{controller}}},"{}":null"#, new(3), new(2))
        };
        for (seed, expected) in [(3, Ok(())), (1, Err(1744))] {
            let rows = table(undo(seed), [1, 2, 4].map(controller).join(","));
            target.insert("account_controllers", rows);
            let found = verify(&source, &target, &ids).map(drop);
            assert_eq!(found, expected, "{seed}");
        }
    });
}

/// The text of an account ID depends on the network that the thread has entered. The review
/// found this comparison outside of it, where every ID of the original network differs.
#[test]
fn the_comparison_reads_ids_of_the_original_network_on_every_thread() {
    let (target, ids, id) = taira(|| (target(), addresses(), new(1)));
    let _other = ChainDiscriminantGuard::enter(753);
    assert_ne!(new(1), id, "this thread must print other IDs");
    assert_eq!(verify(&source(), &target, &ids).unwrap().accounts, 3);
}

#[test]
fn a_wrong_or_missing_address_is_refused_even_if_the_tables_agree() {
    taira(|| {
        let mut ids = addresses();
        ids.insert(old(1), new(2));
        ids.insert(old(2), new(1));
        assert_eq!(verify(&source(), &target(), &ids), Err(1741));
        for seed in [2, 4] {
            ids = addresses();
            ids.remove(&old(seed));
            assert_eq!(verify(&source(), &target(), &ids), Err(1741), "{seed}");
        }
        // Two old accounts on one protocol account.
        ids = addresses();
        ids.insert(old(1), new(9));
        assert_eq!(verify(&source(), &target(), &ids), Err(1742));
    });
}
