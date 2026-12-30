//! What `reconcile` takes from the two States at A, and what it refuses.
//!
//! The pair of States is the one that the comparison itself is tested with. Each case changes
//! one table of the OLD State, and the converted State stays as it is. A program that takes the
//! two signed digests from anywhere else than from both States accepts such a change.
use super::{
    ArchivedRows, CarriedState, Digest as _, Result, Sha256, compared,
    producer::native::{
        inventory::{
            self,
            fixture::{Pair, pair},
        },
        reconstruct::parts,
    },
};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::AccountController;
use norito::json::{self, Value};
use std::{fs, path::Path};

const HISTORY: [[u8; 32]; 4] = [[11; 32], [12; 32], [13; 32], [14; 32]];
const ROOT: [u8; 32] = [15; 32];
/// Files that operation 2 read before both States were compared. Nothing wrote thirteen of them.
const FORMER: [&str; 14] = [
    "source-issue.norito",
    "target-issue.norito",
    "source-principals.norito",
    "target-stakes.norito",
    "source-grants.norito",
    "target-grants.norito",
    "source-movements.bin",
    "target-movements.bin",
    "source-authorities.bin",
    "target-authorities.bin",
    "source-wallet-rows.bin",
    "target-wallet-rows.bin",
    "source-wallet-actions.bin",
    "target-wallet-actions.bin",
];

/// Compare two texts as `reconcile` does, from a folder with nothing but the two States and the
/// root that `convert-state` wrote.
fn compare(
    pair: &Pair,
    source: &str,
    target: &str,
) -> Result<(CarriedState, Vec<String>, ArchivedRows)> {
    let folder = tempfile::tempdir().unwrap();
    write_states(folder.path(), source, target);
    compared(folder.path(), HISTORY, &pair.required, &pair.npos)
}

fn write_states(folder: &Path, source: &str, target: &str) {
    fs::write(folder.join("source.snapshot"), source).unwrap();
    fs::write(folder.join("converted.snapshot"), target).unwrap();
    fs::write(folder.join("source.world"), ROOT).unwrap();
}

fn refusal(pair: &Pair, source: &str, target: &str) -> String {
    match compare(pair, source, target) {
        Ok(_) => panic!("a change of one State was accepted"),
        Err(error) => error.to_string(),
    }
}

/// The State with one table changed. Every other byte stays. The stakes stand beside the World.
fn with_table(state: &str, name: &str, change: &dyn Fn(&str) -> String) -> String {
    let outer = parts(state).unwrap();
    let world = parts(&outer["world"]).unwrap();
    let table = world.get(name).or_else(|| outer.get(name)).expect(name);
    let old = format!("\"{name}\":{table}");
    assert_eq!(state.matches(&old).count(), 1, "{name}");
    let new = format!("\"{name}\":{}", change(table));
    assert_ne!(old, new, "{name}");
    state.replace(&old, &new)
}

/// The key and the text of the first current row of a table that is an object.
fn first_row(table: &str) -> (String, String) {
    let images = parts(table).unwrap();
    let rows = parts(&images["blocks"]).unwrap();
    let (key, row) = rows.first_key_value().expect("the table has a row");
    ((*key).to_owned(), row.to_string())
}

/// The table without that row. Its other text stays, because some tables must keep their form.
fn without_first_row(table: &str) -> String {
    let (key, row) = first_row(table);
    let row = format!("\"{key}\":{row}");
    [format!("{row},"), format!(",{row}"), row]
        .iter()
        .find(|text| table.contains(*text))
        .map(|text| table.replacen(text, "", 1))
        .expect("the text of the row")
}

/// The stake tables are lists.
fn without_first_stake_row(table: &str) -> String {
    let mut table: Value = json::from_str(table).unwrap();
    let rows = table.get_mut("blocks").and_then(Value::as_array_mut);
    rows.expect("a list of rows").remove(0);
    json::to_json(&table).unwrap()
}

#[test]
fn both_states_alone_give_every_signed_value() {
    let pair = pair();
    let folder = tempfile::tempdir().unwrap();
    write_states(folder.path(), &pair.source, &pair.target);
    let read = || compared(folder.path(), HISTORY, &pair.required, &pair.npos).unwrap();
    let (carried, lines, archived) = read();

    // `convert-state` writes the two digests of this same call into `values.json`.
    let rows = inventory::compare(&pair.source, &pair.target, &pair.required, &pair.npos).unwrap();
    let expected = CarriedState {
        source_snapshot: Sha256::digest(&pair.source).into(),
        converted_state: Sha256::digest(&pair.target).into(),
        published_source: ROOT,
        monetary_rows: rows.money,
        external_index: HISTORY[0],
        external_receipts: HISTORY[1],
        all_index: HISTORY[2],
        all_receipts: HISTORY[3],
        obligations: rows.obligations,
    };
    assert_eq!(carried, expected);
    assert_ne!(carried.monetary_rows, carried.obligations);
    assert_eq!(lines, rows.lines);
    assert!(!lines.is_empty(), "the operator reads what was compared");
    // The page of operation 2 must have exactly these rows.
    assert_eq!(archived, rows.archived);

    // The former files say nothing any more, whatever they hold.
    for name in FORMER {
        fs::write(folder.path().join(name), b"rows of another State").unwrap();
    }
    assert_eq!(read(), (expected, lines, archived));
}

#[test]
fn a_change_in_the_old_state_alone_is_refused() {
    let pair = pair();
    compare(&pair, &pair.source, &pair.target).expect("the unchanged pair passes");
    let stranger = {
        let key = KeyPair::from_seed(vec![77; 32], Algorithm::Ed25519);
        let controller = AccountController::single(key.public_key().clone());
        retired_literal(&predecessor_id_bytes(&controller).unwrap(), 369).unwrap()
    };
    let source = pair.source.as_str();
    let cases = [
        // A balance.
        (
            "1745: assets",
            with_table(source, "assets", &|table| {
                let (key, units) = first_row(table);
                let more = units.replacen('"', "\"1", 1);
                table.replacen(
                    &format!("\"{key}\":{units}"),
                    &format!("\"{key}\":{more}"),
                    1,
                )
            }),
        ),
        // A controller. The old release writes it into the address of the account.
        ("1743: accounts", {
            let outer = parts(source).unwrap();
            let world = parts(&outer["world"]).unwrap();
            let (_, definition) = first_row(&world["asset_definitions"]);
            let definition: Value = json::from_str(&definition).unwrap();
            let owner = definition.get("owned_by").and_then(Value::as_str);
            source.replace(owner.expect("a definition has an owner"), &stranger)
        }),
        // A permission.
        (
            "1759: account_permissions",
            with_table(source, "account_permissions", &|table| {
                // The last one stands in the current rows, not in the undo rows.
                let (before, after) = table.rsplit_once("\"name\":\"").unwrap();
                format!("{before}\"name\":\"Z{after}")
            }),
        ),
        // A member of a role.
        (
            "1759: account_roles",
            with_table(source, "account_roles", &without_first_row),
        ),
        // A missing share leaves the validator's declared total unfunded.
        (
            "1760: public_lane_validators",
            with_table(source, "public_lane_stake_shares", &without_first_stake_row),
        ),
        // A missing validator leaves its shares without a seat.
        (
            "1760: public_lane_stake_shares",
            with_table(source, "public_lane_validators", &without_first_stake_row),
        ),
        // A share filed under another staker's key fails the share check itself.
        (
            "1760: public_lane_stake_shares",
            with_table(source, "public_lane_stake_shares", &|table| {
                let mut table: Value = json::from_str(table).unwrap();
                let rows = table
                    .get_mut("blocks")
                    .and_then(Value::as_array_mut)
                    .unwrap();
                let other = rows[1].get("value").unwrap().clone();
                *rows[0].get_mut("value").unwrap() = other;
                json::to_json(&table).unwrap()
            }),
        ),
        // An offline payout.
        (
            "1756: kagemusha_wallet_ledger",
            with_table(source, "kagemusha_wallet_ledger", &without_first_row),
        ),
    ];
    for (reason, source) in cases {
        assert_ne!(source, pair.source, "{reason}");
        let said = refusal(&pair, &source, &pair.target);
        assert_eq!(said, format!("state_comparison_refused={reason}"));
    }
}

#[test]
fn a_copy_of_the_old_state_is_no_converted_state() {
    let pair = pair();
    let said = refusal(&pair, &pair.source, &pair.source);
    assert_eq!(said, "state_comparison_refused=1743: accounts");
}
