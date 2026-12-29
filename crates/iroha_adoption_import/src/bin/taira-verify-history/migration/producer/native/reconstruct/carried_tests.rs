//! The second derivation on a small World, on a thread that has entered the original network or
//! another one.
//!
//! The storage rows and the receipt are not here: they need real multisig rows and real
//! signatures. The ignored test `the_receipt_is_the_only_difference_of_a_converted_state` runs
//! the whole comparison on a real State.
use super::*;
use iroha_adoption_import::{PredecessorDerivation, retired_literal};
use iroha_core::smartcontracts::isi::triggers::set::Set;
use iroha_data_model::{
    Registrable,
    account::{
        AccountDetails, address::ChainDiscriminantGuard, protocol_domains::LOCALNET_GAS_CUSTODY,
    },
    asset::{AssetBalancePolicy, AssetDefinition},
    kagemusha::{KagemushaWalletPayoutKeyV1, KagemushaWalletPayoutRecordV1},
};

const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
const JOURNAL: &str = r#"{"revert":{},"blocks":{"closed":1}}"#;
/// The network that the fixture belongs to, and any other one.
const NETWORKS: [u16; 2] = [super::super::TAIRA_DISCRIMINANT, 753];

/// The offline ledger with one payout of this amount. It names no account, so the conversion
/// keeps its text.
fn payout(amount: u128) -> String {
    let record = KagemushaWalletPayoutRecordV1 {
        key: KagemushaWalletPayoutKeyV1::Unload([5; 32]),
        amount,
        source: [6; 32],
        transaction: [7; 32],
    };
    let row = norito::encode_canonical(&record).unwrap();
    encode_wallet(&Wallet::from([(record.key.ledger_key([8; 32]), row)])).unwrap()
}

/// One definition of the first account, and its whole supply as a balance of that account.
fn money(owner: &str) -> [(&'static str, Cow<'static, str>); 2] {
    let id = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let builder = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[b"unused"]);
    let definition = AssetDefinition::numeric(id.clone(), "coin", AssetBalancePolicy::Global, None)
        .build(&builder);
    let mut definition = json::to_value(&definition).unwrap();
    let Value::Object(fields) = &mut definition else {
        panic!("a definition is an object")
    };
    fields.insert("owned_by".to_owned(), Value::String(owner.to_owned()));
    fields.insert("total_quantity".to_owned(), Value::String("7".to_owned()));
    let definition = json::to_json(&definition).unwrap();
    let table = |row: String| -> Cow<'static, str> {
        Cow::Owned(format!(r#"{{"revert":{{}},"blocks":{{{row}}}}}"#))
    };
    [
        (
            "asset_definitions",
            table(format!(r#""{id}":{definition}"#)),
        ),
        ("assets", table(format!(r#""{id}#{owner}":"7""#))),
    ]
}

/// A source State with two validators, the account that holds their stakes, the protocol
/// account of the genesis and some money, and the World that the conversion makes of it.
struct Fixture {
    state: Parts<'static>,
    source: Parts<'static>,
    target: Parts<'static>,
}

fn fixture() -> Fixture {
    let lanes = super::super::lane_custody::tests::sample();
    let seed = super::super::genesis_escrow_seed().unwrap();
    let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    let protocol =
        PredecessorDerivation::NonSigningKey(vec![seed]).retired_id(LOCALNET_GAS_CUSTODY);
    let protocol = retired_literal(&protocol, super::super::TAIRA_DISCRIMINANT).unwrap();
    let details = AccountDetails::new(Default::default(), None, None, Vec::new());
    let details = json::to_json(&details).unwrap();
    let accounts: Vec<_> = lanes
        .accounts
        .iter()
        .chain([&protocol])
        .map(|old| format!(r#""{old}":{details}"#))
        .collect();
    let accounts = format!(r#"{{"revert":{{}},"blocks":{{{}}}}}"#, accounts.join(","));
    let triggers = json::to_json(&Set::default()).unwrap();

    let contracts = ["contract_code", "contract_manifests", "contract_instances"];
    let mut source: Parts<'static> = IDENTITIES
        .iter()
        .copied()
        .chain(contracts)
        .chain([
            "asset_escrows",
            "vpn_leases",
            "bonds",
            "nft_custody_records",
            "game_sessions",
        ])
        .map(|name| (name, Cow::Borrowed(EMPTY)))
        .collect();
    source.insert("accounts", Cow::Owned(accounts));
    source.insert(
        "parameters",
        Cow::Borrowed(r#"{"revert":null,"blocks":{}}"#),
    );
    source.insert("triggers", Cow::Owned(triggers.clone()));
    source.insert("sumeragi_lanes", Cow::Owned(lanes.source));
    source.extend(money(&lanes.accounts[0]));
    source.insert("kagemusha_wallet_ledger", Cow::Owned(payout(12)));

    let mut target: Parts<'static> = contracts
        .into_iter()
        .chain(["contract_subject_bindings"])
        .map(|name| (name, Cow::Borrowed(EMPTY)))
        .collect();
    target.insert("triggers", Cow::Owned(triggers));
    target.insert("sumeragi_lanes", Cow::Owned(lanes.target));
    target.insert("runtime_change_sets", Cow::Borrowed(JOURNAL));
    target.insert(
        "runtime_selection",
        Cow::Borrowed(r#"{"revert":null,"blocks":2}"#),
    );
    target.insert(
        "runtime_definitions",
        Cow::Borrowed(r#"{"revert":{},"blocks":{"new":6}}"#),
    );
    // The converter writes the balances here. The comparison with them does not use it, and its
    // own tests have rows that no converter made.
    let _network = ChainDiscriminantGuard::enter(super::super::TAIRA_DISCRIMINANT);
    let (converted, _) = account_projection(&source, &escrow).unwrap();
    for name in [
        "accounts",
        "account_controllers",
        "account_aliases",
        "account_rekey_records",
        "asset_definitions",
        "assets",
    ] {
        let table = converted.as_object().and_then(|tables| tables.get(name));
        target.insert(name, Cow::Owned(both_images(table.unwrap()).unwrap()));
    }
    target.insert("kagemusha_wallet_ledger", Cow::Owned(payout(12)));
    Fixture {
        state: Parts::from([
            ("public_lane_validators", Cow::Owned(lanes.validators)),
            ("public_lane_stake_custody", Cow::Owned(lanes.custody)),
        ]),
        source,
        target,
    }
}

impl Fixture {
    fn check(&self, target: &Parts<'_>) -> Checked<()> {
        let projection = Projection {
            root: "2".to_owned(),
            definitions: r#"{"new":6}"#.to_owned(),
        };
        verify_tables(
            &self.state,
            &self.source,
            target,
            &Outcomes::new(),
            JOURNAL,
            &projection,
        )
        .map(drop)
        .map_err(|refusal| refusal.code)
    }
}

/// `verify_against` enters the original network before it calls this comparison. Without the
/// guard inside the converters the thread of the other network refuses with 1098.
#[test]
fn the_tables_after_the_receipt_are_compared_alike_on_a_thread_of_another_network() {
    for network in NETWORKS {
        let _thread = ChainDiscriminantGuard::enter(network);
        let fixture = fixture();
        assert_eq!(fixture.check(&fixture.target), Ok(()), "{network}");
    }
}

/// Operation 2 reads the converted State from a file. It must not rely on the comparison that
/// `convert-state` made before it wrote that file.
#[test]
fn a_changed_balance_controller_or_payout_in_the_file_is_refused() {
    for network in NETWORKS {
        let _thread = ChainDiscriminantGuard::enter(network);
        let fixture = fixture();
        let balances = fixture.target["assets"].replace(r#":"7""#, r#":"8""#);
        let supply = fixture.target["asset_definitions"]
            .replace(r#""total_quantity":"7""#, r#""total_quantity":"8""#);
        for (name, changed, code) in [
            ("accounts", EMPTY.to_owned(), 1743),
            ("account_controllers", EMPTY.to_owned(), 1744),
            ("assets", balances, 1745),
            ("assets", EMPTY.to_owned(), 1745),
            // The file holds the old address of the owner.
            ("assets", fixture.source["assets"].to_string(), 1745),
            ("asset_definitions", supply, 1746),
            (
                "account_aliases",
                r#"{"revert":{},"blocks":{"driver":"nobody"}}"#.to_owned(),
                1747,
            ),
            (
                "account_rekey_records",
                r#"{"revert":{},"blocks":{"driver":{}}}"#.to_owned(),
                1748,
            ),
            ("kagemusha_wallet_ledger", payout(13), 1756),
            ("kagemusha_wallet_ledger", EMPTY.to_owned(), 1756),
        ] {
            let mut target = fixture.target.clone();
            assert_ne!(target[name], changed, "{name}");
            target.insert(name, Cow::Owned(changed));
            assert_eq!(fixture.check(&target), Err(code), "{name} {network}");
        }
        for (name, code) in [("kagemusha_wallet_ledger", 80), ("assets", 1740)] {
            let mut target = fixture.target.clone();
            target.remove(name);
            assert_eq!(fixture.check(&target), Err(code), "{name} {network}");
        }
    }
}

#[test]
fn each_table_after_the_receipt_is_compared_with_the_source() {
    let fixture = fixture();
    let undo = r#"{"revert":{"row":null},"blocks":{}}"#;
    let lanes = &fixture.target["sumeragi_lanes"];
    let triggers = &fixture.target["triggers"];
    for (name, changed, code) in [
        (
            "sumeragi_lanes",
            lanes.replace(r#""incarnations":3"#, r#""incarnations":4"#),
            1658,
        ),
        (
            "sumeragi_lanes",
            fixture.source["sumeragi_lanes"].to_string(),
            1659,
        ),
        ("contract_code", undo.to_owned(), 1644),
        ("contract_manifests", undo.to_owned(), 1644),
        ("contract_instances", undo.to_owned(), 1644),
        ("contract_subject_bindings", undo.to_owned(), 1644),
        (
            "triggers",
            triggers.replacen(r#""revert":{}"#, r#""revert":{"row":null}"#, 1),
            1644,
        ),
        ("runtime_change_sets", EMPTY.to_owned(), 1281),
        (
            "runtime_selection",
            r#"{"revert":null,"blocks":3}"#.to_owned(),
            1282,
        ),
        (
            "runtime_definitions",
            r#"{"revert":{},"blocks":{"new":7}}"#.to_owned(),
            1284,
        ),
        (
            "runtime_definitions",
            r#"{"revert":{"new":null},"blocks":{"new":6}}"#.to_owned(),
            1285,
        ),
    ] {
        let mut target = fixture.target.clone();
        assert_ne!(target[name], changed, "{name}");
        target.insert(name, Cow::Owned(changed));
        assert_eq!(fixture.check(&target), Err(code), "{name}");
    }
    for name in ["triggers", "sumeragi_lanes", "contract_code"] {
        let mut target = fixture.target.clone();
        target.remove(name);
        assert_eq!(fixture.check(&target), Err(1341), "{name}");
    }
}
