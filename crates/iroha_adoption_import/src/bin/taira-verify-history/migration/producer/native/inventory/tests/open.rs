//! One row of every kind that ordinary accounts leave behind, in both States.

use super::{
    super::{
        super::{open_rows, owners, state_rows::Rekey},
        fixture::bare,
        open_acts::{opened, stored},
        stake_acts::{joined, object},
        work_acts::ended,
    },
    *,
};

const STORAGE: &str = "smart_contract_state";
const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
/// The tables with one row that goes on. The domains come on top.
const CARRIED: [&str; 13] = [
    "asset_escrows",
    "bond_entitlements",
    "bonds",
    "identifier_claims",
    "identifier_policies",
    "ministry_agenda_proposals",
    "musubi_pin_outbox_high_waters",
    "nfts",
    "ram_lfe_program_policies",
    "repo_agreements",
    "rwas",
    "settlement_receipts",
    STORAGE,
];
/// The tables without a row that goes on.
const LEFT: [&str; 5] = [
    "contract_code_upload_chunks",
    "contract_code_uploads",
    "game_sessions",
    "nft_custody_records",
    "vpn_leases",
];

fn filled(last_block: bool) -> Pair {
    let accounts = [old(1), old(5)];
    let accounts = accounts.each_ref().map(String::as_str);
    let mut pair = pair();
    pair.source = opened(&pair.source, accounts, last_block, false, true);
    pair.target = opened(&pair.target, accounts, last_block, true, true);
    pair
}

/// The State with another text of one table of its World, or without the table.
pub(super) fn with(state: &str, name: &str, table: Option<&str>) -> String {
    let mut members = parts(state).unwrap();
    let text = members.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    assert!(world.remove(name).is_some(), "{name}");
    world.extend(table.map(|table| (name, Cow::Borrowed(table))));
    let world = joined(&world);
    members.insert("world", Cow::Owned(world));
    joined(&members)
}

/// The one list of all modules, from the old State alone.
pub(super) fn everything_left(source: &str) -> Vec<open_rows::Archived> {
    listed(source, &addresses(source), reconstruct::archived::collect)
}

/// The registered accounts of an old State with their new IDs, as the converter has them.
pub(super) fn addresses(source: &str) -> BTreeMap<String, String> {
    let state = parts(source).unwrap();
    let accounts = reconstruct::source_accounts(&world(&state).unwrap());
    accounts.unwrap().addresses
}

/// What one module of the converter puts in the list.
pub(super) fn listed(
    source: &str,
    addresses: &BTreeMap<String, String>,
    module: impl FnOnce(
        &reconstruct::archived::Old<'_>,
    ) -> Result<Vec<open_rows::Archived>, Vec<String>>,
) -> Vec<open_rows::Archived> {
    const HEIGHT: u64 = 12;
    let mut state = parts(source).unwrap();
    let text = state.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    let settled = stakes::settle(&mut state, &mut world, HEIGHT).unwrap();
    module(&reconstruct::archived::Old {
        state: &state,
        addresses,
        world: &world,
        height: HEIGHT,
        settled: &settled,
    })
    .unwrap()
}

/// The refusal if the table of the converted State has this text.
pub(super) fn found(pair: &Pair, name: &str, table: Option<&str>) -> Option<(u32, &'static str)> {
    let target = with(&pair.target, name, table);
    let rows = compare(&pair.source, &target, &pair.required, &pair.npos);
    rows.err().map(|refusal| (refusal.code, refusal.table))
}

#[test]
fn every_row_goes_on_or_is_in_the_list() {
    // The call stands in both images of its domain.
    for (last_block, left) in [(false, [10, 0]), (true, [11, 2])] {
        // The triggers, the attempt and the programs come on top.
        let work = ended(last_block);
        // So do the rows of the contract that no rule can convert.
        let [stored, unread, before] = stored(last_block);
        let archived = left[0] + work[0] + unread + before;
        let undone = left[1] + work[1] + before;
        let rows = run(&filled(last_block)).unwrap();
        assert!(rows.lines[1].starts_with("Compared balances: 4. "));
        assert_eq!(
            rows.lines[6..8],
            [
                format!(
                    "Compared rows that any account can leave behind: 12, and {archived} in the \
                     list of the archive. Escrows that hold less than they owe: 0."
                ),
                format!(
                    "Compared rows in the storage of contracts: {stored}. Unchanged, because no \
                     rule can convert them: {unread}."
                ),
            ]
        );
        assert_eq!(rows.archived.len(), archived);
        // Of the rows in the other tables, only the removed part of an upload and the call stand
        // in the image before A.
        let undo = rows.archived.iter().filter(|row| row.undo);
        assert_eq!(undo.count(), undone);
        let tables: BTreeSet<_> = rows.archived.iter().map(|row| row.table).collect();
        assert!(LEFT.iter().all(|table| tables.contains(table)));
    }
}

/// Every single place of an account in every converted table.
#[test]
fn another_account_in_a_row_is_refused() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let pair = filled(false);
    let stranger = new(6);
    for table in CARRIED
        .into_iter()
        .filter(|name| *name != STORAGE)
        .chain([DOMAINS])
    {
        let text = table_of(&pair.target, table);
        let words = text.split(|c: char| !c.is_alphanumeric());
        let ids: BTreeSet<_> = words
            .filter(|word| AccountId::parse_encoded(word).is_ok())
            .collect();
        assert!(!ids.is_empty(), "{table} names no account");
        for id in ids {
            for (at, _) in text.match_indices(id) {
                let mut other = text.clone();
                other.replace_range(at..at + id.len(), &stranger);
                // The owner of a domain has its own comparison, which comes first.
                let owner = table == DOMAINS && text[..at].ends_with(r#""owned_by":""#);
                let code = if owner { AUTHORITY } else { OPEN };
                assert_eq!(
                    found(&pair, table, Some(&other)),
                    Some((code, table)),
                    "{table}, byte {at}"
                );
            }
        }
    }
}

#[test]
fn another_number_or_word_in_a_row_is_refused() {
    let pair = filled(false);
    for (table, from, to) in [
        (
            "asset_escrows",
            r#""remaining_amount":"5""#,
            r#""remaining_amount":"6""#,
        ),
        ("bond_entitlements", r#""units":"1""#, r#""units":"2""#),
        (
            "bonds",
            r#""coupon_rate_bps":650"#,
            r#""coupon_rate_bps":651"#,
        ),
        // The list of holders that starts again.
        (
            "bonds",
            r#""after_asset":null,"after_escrow":null"#,
            r#""after_asset":null,"after_escrow":"any""#,
        ),
        (
            DOMAINS,
            r#""kaigi_relay_allowlist""#,
            r#""kaigi_relay_allowlists""#,
        ),
        (
            "identifier_claims",
            r#""verified_at_ms":1"#,
            r#""verified_at_ms":2"#,
        ),
        (
            "identifier_policies",
            r#""active":true"#,
            r#""active":false"#,
        ),
        ("ministry_agenda_proposals", "\"see ", "\"saw "),
        (
            "musubi_pin_outbox_high_waters",
            r#""revision":2"#,
            r#""revision":3"#,
        ),
        ("nfts", r#""note""#, r#""notes""#),
        (
            "ram_lfe_program_policies",
            r#""active":true"#,
            r#""active":false"#,
        ),
        (
            "repo_agreements",
            r#""haircut_bps":100"#,
            r#""haircut_bps":101"#,
        ),
        ("rwas", r#""held_quantity":"0""#, r#""held_quantity":"1""#),
        (
            "settlement_receipts",
            r#""block_height":7"#,
            r#""block_height":8"#,
        ),
        (STORAGE, "/Owner\"", "/Owned\""),
    ] {
        let text = table_of(&pair.target, table);
        assert_eq!(text.matches(from).count(), 1, "{table}: {from}");
        let refused = found(&pair, table, Some(&text.replace(from, to)));
        assert_eq!(refused, Some((OPEN, table)), "{table}: {from}");
    }
}

#[test]
fn a_lost_row_a_new_row_and_a_lost_table_are_refused() {
    let pair = filled(false);
    for table in CARRIED {
        assert_eq!(found(&pair, table, Some(EMPTY)), Some((OPEN, table)));
    }
    // A lost identifier rule takes its claims with it, and nothing else would show it.
    let mut lost = filled(false);
    for table in ["identifier_policies", "identifier_claims"] {
        lost.target = with(&lost.target, table, Some(EMPTY));
    }
    assert_eq!(refused(&lost), Some((OPEN, "identifier_policies")));
    for table in CARRIED.into_iter().chain(LEFT) {
        assert_eq!(found(&pair, table, None), Some((FORM, table)));
    }
    assert_eq!(refused(&bare()), Some((FORM, "asset_escrows")));

    for table in ["nfts", "rwas"] {
        let source = with(&pair.source, table, Some(EMPTY));
        let rows = compare(&source, &pair.target, &pair.required, &pair.npos);
        let refusal = rows.unwrap_err();
        assert_eq!((refusal.code, refusal.table), (OPEN, table));
    }
}

/// The converted State does not have these rows. So the old ones must be finished.
#[test]
fn a_row_that_still_holds_something_may_not_be_missing() {
    let pair = filled(false);
    let back = format!(r#""released_to":"{}""#, old(1));
    for (table, from, to) in [
        ("vpn_leases", r#""Settled""#, r#""Active""#),
        ("game_sessions", r#""liability":"0""#, r#""liability":"4""#),
        ("game_sessions", r#""remaining":"0""#, r#""remaining":"4""#),
        ("game_sessions", r#""claimed":true"#, r#""claimed":false"#),
        (
            "game_sessions",
            r#""released_at_height":9"#,
            r#""released_at_height":null"#,
        ),
        (
            "nft_custody_records",
            back.as_str(),
            r#""released_to":null"#,
        ),
    ] {
        let text = table_of(&pair.source, table);
        assert_eq!(text.matches(from).count(), 1, "{table}: {from}");
        let source = with(&pair.source, table, Some(&text.replace(from, to)));
        let rows = compare(&source, &pair.target, &pair.required, &pair.npos);
        let refusal = rows.unwrap_err();
        assert_eq!((refusal.code, refusal.table), (OPEN, table), "{from}");
    }
}

#[test]
fn a_game_only_in_the_undo_rows_cannot_justify_a_returned_item() {
    let mut pair = filled(true);
    let games = table_of(&pair.source, "game_sessions");
    let images = parts(&games).unwrap();
    let undo = images["revert"].as_ref();
    assert_ne!(undo, "{}");
    let removed = object([("revert", undo), ("blocks", "{}")]);
    pair.source = with(&pair.source, "game_sessions", Some(&removed));
    assert_eq!(refused(&pair), Some((OPEN, "nft_custody_records")));
}

#[test]
fn another_row_before_the_last_block_is_refused() {
    let pair = filled(true);
    for (table, from, to) in [
        // The item belonged to another account.
        ("nfts", new(5), new(6)),
        // The row was not there.
        (
            "musubi_pin_outbox_high_waters",
            format!(r#"{{"{}":null}}"#, new(5)),
            "{}".to_owned(),
        ),
    ] {
        let text = table_of(&pair.target, table);
        assert_eq!(text.matches(&from).count(), 1, "{table}: {from}");
        let refused = found(&pair, table, Some(&text.replace(&from, &to)));
        assert_eq!(refused, Some((OPEN, table)));
    }
}

/// Nothing is wrong with the conversion, so this is a number for the operators and no refusal.
#[test]
fn an_escrow_that_holds_less_than_it_owes_is_counted() {
    let mut pair = filled(false);
    let owes = |units| format!(r#""remaining_amount":"{units}""#);
    swap(&mut pair.source, "asset_escrows", &owes(5), &owes(6));
    swap(&mut pair.target, "asset_escrows", &owes(5), &owes(6));
    let rows = run(&pair).unwrap();
    assert!(rows.lines[6].ends_with("Escrows that hold less than they owe: 1."));
}

/// The page counts the unread rows for each contract. The path has only a digest of its address.
#[test]
fn a_contract_row_that_goes_on_unread_stands_beside_its_contract() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let pair = filled(true);
    let [old, new] = [&pair.source, &pair.target].map(|state| parts(state).unwrap());
    let [plain, target] = [&old, &new].map(|state| world(state).unwrap());
    let addresses = addresses(&pair.source);
    let names = source::Names::new(&plain, &addresses).unwrap();
    let named = addresses.keys().cloned().collect();
    // Only the keys of this table matter here.
    let mut bound = world(&old).unwrap();
    let table = r#"{"revert":{"another":null},"blocks":{"contract":{}}}"#;
    bound.insert("contract_subject_bindings", Cow::Borrowed(table));
    for (world, contract) in [(&plain, "unknown"), (&bound, "contract")] {
        let found = contract_rows::compare(world, &target, &names, &named).unwrap();
        assert!(!found.archived.is_empty());
        for row in found.archived {
            assert_eq!((row.kept, row.contract.as_str()), (true, contract));
        }
    }
}

/// Anybody can store such a row, so it must not stop the cut. Nobody may change it either.
#[test]
fn a_contract_row_that_no_rule_can_convert_keeps_its_bytes_in_both_images() {
    let pair = filled(true);
    let rows = run(&pair).unwrap();
    let kept = |undo: bool| -> BTreeSet<&str> {
        let rows = rows.archived.iter();
        rows.filter(|row| (row.kept, row.undo) == (true, undo))
            .map(|row| {
                assert_eq!(row.table, STORAGE);
                // The contract of these rows is not registered in the small State.
                assert_eq!(row.contract, "unknown");
                row.key.as_str()
            })
            .collect()
    };
    let paths = kept(false);
    assert_eq!(paths, kept(true));
    assert_eq!(paths.len(), stored(true)[1]);

    let table = table_of(&pair.target, STORAGE);
    let images = parts(&table).unwrap();
    for (image, end) in [("blocks", ""), ("revert", "}")] {
        let other = ["blocks", "revert"].into_iter().find(|name| *name != image);
        let other = other.unwrap();
        let rows: BTreeMap<String, Value> = json::from_str(&images[image]).unwrap();
        for path in &paths {
            let refused = |rows: &BTreeMap<String, Value>| {
                let rows = json::to_json(rows).unwrap();
                let table = object([(image, rows.as_str()), (other, images[other].as_ref())]);
                found(&pair, STORAGE, Some(&table))
            };
            let mut lost = rows.clone();
            let row = json::to_json(&lost.remove(*path).unwrap()).unwrap();
            assert_eq!(refused(&lost), Some((OPEN, STORAGE)), "{path} is missing");
            // One more byte at the end of the value.
            let longer = row.strip_suffix(&format!("]{end}")).unwrap();
            let longer = json::from_str(&format!("{longer},7]{end}")).unwrap();
            let mut changed = rows.clone();
            changed.insert((*path).to_owned(), longer);
            assert_eq!(refused(&changed), Some((OPEN, STORAGE)), "{path} differs");
        }
    }
}

#[test]
fn an_account_in_the_old_form_in_the_storage_of_a_contract_is_refused() {
    let pair = filled(false);
    let old = table_of(&pair.source, STORAGE);
    assert_eq!(found(&pair, STORAGE, Some(&old)), Some((FORM, STORAGE)));
}

/// The storage as `state_rows` converts it. The rows of `kept` stay as they are.
fn rekeyed(raw: &str, addresses: &BTreeMap<String, String>, kept: &BTreeSet<&str>) -> String {
    let mut rekey = Rekey::new(addresses, std::iter::empty()).unwrap();
    let images = parts(raw).unwrap();
    let mut row = |path: String, value: Vec<u8>| {
        if kept.contains(path.as_str()) {
            return (path, json::to_value(&value).unwrap());
        }
        let (path, value) = rekey.row(path.parse().unwrap(), value).unwrap();
        (path.to_string(), json::to_value(&value).unwrap())
    };
    let now: BTreeMap<String, Vec<u8>> = json::from_str(&images["blocks"]).unwrap();
    let now: Map = now
        .into_iter()
        .map(|(path, value)| row(path, value))
        .collect();
    let undo: Map = json::from_str(&images["revert"]).unwrap();
    let undo: Map = undo
        .into_iter()
        .map(|(path, before)| {
            let value = json::from_value(before.get("value").unwrap().clone()).unwrap();
            let (path, value) = row(path, value);
            (
                path,
                Value::Object(Map::from([("value".to_owned(), value)])),
            )
        })
        .collect();
    let [undo, now] = [undo, now].map(|rows| json::to_json(&Value::Object(rows)).unwrap());
    object([("revert", undo.as_str()), ("blocks", now.as_str())])
}

/// The converter reads the same old State, and the comparison accepts what it makes. Both have
/// the same list of rows for the archive. Neither calls the other.
#[test]
fn the_converter_and_the_reader_give_one_answer_for_every_kind_of_row() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for last_block in [false, true] {
        let pair = filled(last_block);
        let state = parts(&pair.source).unwrap();
        let mut world = world(&state).unwrap();
        let addresses = reconstruct::source_accounts(&world).unwrap().addresses;
        let domains = owners::convert(DOMAINS, &world[DOMAINS], &addresses).unwrap();
        world.insert(DOMAINS, Cow::Owned(domains));
        let open = open_rows::convert(&world, &addresses).unwrap();
        assert!(open.refused.is_empty(), "{:?}", open.refused);

        // The list of the State for the cut, of `convert-state` and of the page.
        let list = everything_left(&pair.source);
        let kept = list.iter().filter(|row| row.kept && row.table == STORAGE);
        let kept: BTreeSet<_> = kept.map(|row| row.key.as_str()).collect();
        assert_eq!(kept.len(), stored(last_block)[1]);
        let storage = rekeyed(&world[STORAGE], &addresses, &kept);
        let mut target = with(&pair.target, STORAGE, Some(&storage));
        for table in CARRIED.into_iter().chain(LEFT).chain([DOMAINS]) {
            if table != STORAGE {
                target = with(&target, table, Some(&open.tables[table]));
            }
        }
        let rows = compare(&pair.source, &target, &pair.required, &pair.npos).unwrap();
        assert_eq!(rows.lines, run(&pair).unwrap().lines);
        let listed: BTreeSet<ArchivedRow> = list.iter().map(convert::place).collect();
        assert_eq!(rows.archived, listed);
        assert_eq!(list.len(), listed.len());
    }
}
