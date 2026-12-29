//! The list of the returned stakes, made from complete texts of an old State.
use super::{
    super::{
        lists::tests::{address, groups_of, known},
        sha,
    },
    *,
};
use crate::migration::producer::native::{inventory::fixture::pair, reconstruct::parts};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountController,
    asset::{AssetBalanceScope, AssetDefinitionId},
    parameter::system::SumeragiNposParameters,
    sccp::escrow::sccp_taira_xor_asset_definition_id,
};
use iroha_model_base::{metadata::Metadata, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::{Encode as _, decode_adaptive},
    json::{self, Value},
};
use std::collections::BTreeMap;

const HEIGHT: u64 = 12;

/// A stake share as the old release stores it.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneStakeShare")]
struct Share {
    lane_id: LaneId,
    validator: AccountController,
    staker: AccountController,
    bonded: Quantity,
    pending_unbonds: BTreeMap<Hash, Withdrawal>,
    metadata: Metadata,
}

#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneUnbonding")]
struct Withdrawal {
    request_id: Hash,
    amount: Quantity,
    release_at_ms: u64,
    slashable_through_height: u64,
    liability_release_height: u64,
}

/// The balance that holds all stakes.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
struct Asset {
    account: AccountController,
    definition: AssetDefinitionId,
    scope: AssetBalanceScope,
}

/// Key and value of each row.
type Rows = Vec<(Vec<u8>, Vec<u8>)>;

/// The State with other rows in one of the stake tables. Every other byte stays.
fn with_rows(source: &str, name: &str, change: impl FnOnce(&mut Rows)) -> String {
    let table = parts(source).unwrap()[name].clone().into_owned();
    let value: Value = json::from_str(&table).unwrap();
    let bytes = |row: &Value, field: &str| {
        let blob = row.get(field).and_then(|blob| blob.get("encoded_hex"));
        hex::decode(blob.and_then(Value::as_str).unwrap()).unwrap()
    };
    let blocks = value.get("blocks").and_then(Value::as_array).unwrap();
    let mut rows: Rows = blocks
        .iter()
        .map(|row| (bytes(row, "key"), bytes(row, "value")))
        .collect();
    change(&mut rows);
    let rows: Vec<_> = rows
        .iter()
        .map(|(key, value)| {
            format!(
                r#"{{"key":{{"encoded_hex":"{}"}},"value":{{"encoded_hex":"{}"}}}}"#,
                hex::encode(key),
                hex::encode(value)
            )
        })
        .collect();
    let new = format!(r#""{name}":{{"revert":[],"blocks":[{}]}}"#, rows.join(","));
    once(source, &format!("\"{name}\":{table}"), &new)
}

fn once(source: &str, old: &str, new: &str) -> String {
    assert_eq!(source.matches(old).count(), 1, "{old}");
    source.replacen(old, new, 1)
}

fn add(sum: &mut Quantity, amount: u32) {
    *sum = sum.checked_add(&Quantity::from(amount)).unwrap();
}

/// The owner of the second stake had 4 with the first validator too, and withdraws all of it.
fn with_a_foreign_stake(source: &str) -> String {
    let source = with_rows(source, "public_lane_stake_shares", |rows| {
        let [first, second]: [Share; 2] =
            [0, 1].map(|row: usize| decode_adaptive(&rows[row].1).unwrap());
        let request_id = Hash::new(b"synthetic withdrawal");
        let share = Share {
            staker: second.staker,
            bonded: Quantity::zero(),
            pending_unbonds: BTreeMap::from([(
                request_id,
                Withdrawal {
                    request_id,
                    amount: Quantity::from(4u32),
                    release_at_ms: 1_800_000_000_000,
                    slashable_through_height: 28_800,
                    liability_release_height: 39_600,
                },
            )]),
            ..first
        };
        let key = (share.lane_id, share.validator.clone(), share.staker.clone());
        rows.push((key.encode(), share.encode()));
    });
    let source = with_rows(&source, "public_lane_stake_custody", |rows| {
        let mut held: (Asset, Quantity) = decode_adaptive(&rows[0].1).unwrap();
        add(&mut held.1, 4);
        rows[0].1 = held.encode();
    });
    let source = with_rows(&source, "public_lane_stake_reserves", |rows| {
        let mut held: Quantity = decode_adaptive(&rows[0].1).unwrap();
        assert_eq!(held, Quantity::from(56u32));
        add(&mut held, 4);
        rows[0].1 = held.encode();
    });
    // The money lies on the escrow account, and the State names its currency.
    let source = once(&source, r#":"56""#, r#":"60""#);
    let name = SumeragiNposParameters::PARAMETER_ID_STR;
    let coin = sccp_taira_xor_asset_definition_id();
    let payload = format!(r#"{{"id":"{name}","payload":{{"xor_asset_definition_id":"{coin}"}}}}"#);
    once(
        &source,
        r#""parameters":{"revert":null,"blocks":{}}"#,
        &format!(r#""parameters":{{"revert":null,"blocks":{{"custom":{{"{name}":{payload}}}}}}}"#),
    )
}

/// The list of a State with one stake that returns, for a complete page.
pub(in super::super) fn example() -> List {
    list(&with_a_foreign_stake(&pair().source), HEIGHT).unwrap()
}

#[test]
fn the_page_says_in_plain_words_that_nothing_returns() {
    let page = list(&pair().source, HEIGHT).unwrap();
    let page = page.page(&known(&[]));
    let rule = STAKES.rule.len();
    assert_eq!(page[1..=rule], *STAKES.rule);
    assert_eq!(
        page[rule + 1],
        "  None. No account gets a stake back, and no validator is removed."
    );
    let numbers = format!(
        "  In numbers: {NOTHING} returned_stakes_sha256={}",
        hex::encode(sha(b""))
    );
    assert_eq!(page[rule + 2], numbers);
    assert_eq!(page[rule + 3], "  Complete list: returned-stakes.txt");
    assert_eq!(page.len(), rule + 4);
}

#[test]
fn the_list_has_each_stake_that_returns_and_the_page_has_their_sum() {
    let source = with_a_foreign_stake(&pair().source);
    let found = convert::returned_stakes(&source, HEIGHT).unwrap();
    let [row, counts] = found.as_slice() else {
        panic!("one row and the counts: {found:?}")
    };
    assert!(row.starts_with("returned_stake lane=0 validator="), "{row}");
    assert!(row.ends_with(" bonded=0 withdrawals=1 waiting=4"), "{row}");
    assert!(
        counts.starts_with(
            "returned_stakes=1 withdrawals=1 removed_validators=0 returned_sum=4 \
             returned_stakes_sha256="
        ),
        "{counts}"
    );
    let list = list(&source, HEIGHT).unwrap();
    assert_eq!(list.lines().collect::<Vec<_>>(), [row]);
    assert_eq!(list.file().1, format!("{row}\n").as_bytes());
    assert_eq!(list.numbers(), *counts);
    let group = "    table=public_lane_stake_shares rows=1 owners=1 sum=4 \
                 reason=\"the stake of another account than the validator\"";
    assert_eq!(groups_of(&list), [group.to_owned()]);
    let page = list.page(&known(&[]));
    assert_eq!(page[1..=STAKES.rule.len()], *STAKES.rule);
    assert_eq!(page[STAKES.rule.len() + 1], STAKES.some);
    assert_eq!(page[page.len() - 2], format!("  In numbers: {counts}"));
    // Only the file names a stranger.
    assert!(!page.contains(&format!("    {row}")));
    assert!(!page.iter().any(|line| line.contains("None.")));
}

/// The rows and the last line, as the conversion prints them.
fn printed(rows: &[String], [stakes, withdrawals, removed]: [usize; 3], sum: &str) -> Vec<String> {
    let text: String = rows.iter().flat_map(|row| [row.as_str(), "\n"]).collect();
    let digest = hex::encode(sha(text.as_bytes()));
    let mut found = rows.to_vec();
    found.push(format!(
        "returned_stakes={stakes} withdrawals={withdrawals} removed_validators={removed} \
         returned_sum={sum} returned_stakes_sha256={digest}"
    ));
    found
}

fn stake(validator: &str, owner: &str, bonded: &str, waiting: &str) -> String {
    format!(
        "returned_stake lane=0 validator={validator} owner={owner} bonded={bonded} withdrawals=1 \
         waiting={waiting}"
    )
}

/// Each reason is one of three fixed texts, however many accounts there are.
#[test]
fn stakes_and_removed_validators_are_counted_by_their_reason() {
    let [validator, removed, a, b] = [11, 12, 13, 14].map(address);
    let rows = |owners: [&str; 2]| {
        let mut rows = vec![
            format!("removed_validator lane=0 validator={removed} peer=synthetic"),
            stake(&validator, owners[0], "3", "0.5"),
            stake(&validator, owners[1], "0", "4"),
            stake(&removed, &removed, "5", "0"),
        ];
        rows.sort_unstable();
        rows
    };
    let found = checked(&printed(&rows([&a, &b]), [3, 3, 1], "12.5")).unwrap();
    let groups = [
        "    table=public_lane_stake_shares rows=1 owners=1 sum=5 reason=\"the own stake of a \
         validator that is removed\"",
        "    table=public_lane_stake_shares rows=2 owners=2 sum=7.5 reason=\"the stake of another \
         account than the validator\"",
        "    table=public_lane_validators rows=1 owners=1 reason=\"registered after the genesis \
         and holds no office\"",
    ];
    assert_eq!(groups_of(&found), groups.map(str::to_owned));
    // Other accounts, the same lines.
    let [c, d] = [15, 16].map(address);
    let other = checked(&printed(&rows([&c, &d]), [3, 3, 1], "12.5")).unwrap();
    assert_eq!(groups_of(&other), groups_of(&found));
    assert_ne!(other.numbers(), found.numbers());
    // A validator of the genesis reads his own rows. Nobody else could make them.
    let page = found.page(&known(&[&removed]));
    let own: Vec<_> = rows([&a, &b])
        .into_iter()
        .filter(|row| row.contains(&removed))
        .map(|row| format!("    {row}"))
        .collect();
    assert_eq!(page[page.len() - 4..page.len() - 2], own);
}

/// The words must fit the numbers, and a list without the numbers does not exist.
#[test]
fn a_count_that_does_not_fit_its_list_is_refused() {
    let [a, b] = [11, 12].map(address);
    let row = stake(&a, &b, "3", "1");
    let rows = std::slice::from_ref(&row);
    let nothing = printed(&[], [0; 3], "0");
    assert!(nothing[0].starts_with(NOTHING));
    assert!(checked(&nothing).is_ok());
    let good = printed(rows, [1, 1, 0], "4");
    assert!(checked(&good).is_ok());
    let count = good[1].clone();
    for found in [
        vec![],
        vec![row.clone()],
        vec![count.clone()],
        vec![row.clone(), nothing[0].clone()],
        printed(rows, [2, 1, 0], "4"),
        printed(rows, [1, 1, 1], "4"),
        printed(rows, [1, 1, 0], "5"),
        printed(&[], [0; 3], "1"),
        // Another row under the old numbers, a row of an unknown form, and no digest.
        vec![stake(&a, &b, "1", "3"), count.clone()],
        printed(&[row.replace("returned_stake ", "stake ")], [1, 1, 0], "4"),
        printed(&[row.replace(" waiting=", " rest=")], [1, 1, 0], "4"),
        vec![
            row.clone(),
            count
                .split(" returned_stakes_sha")
                .next()
                .unwrap()
                .to_owned(),
        ],
    ] {
        assert!(checked(&found).is_err(), "{found:?}");
    }
    // A State whose tables cannot be read gives no list.
    assert!(list(r#"{"world":{}}"#, HEIGHT).is_err());
}
