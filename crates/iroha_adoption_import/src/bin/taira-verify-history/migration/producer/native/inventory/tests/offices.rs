//! One row of every kind that the offices of the network leave, in both States.

use super::{
    super::{
        super::{asset_state, state_rows::Rekey},
        office_acts::{CARRIED, ENDED, HOLDERS, OFFICES, UNDONE, appointed},
        open_acts::extended,
        stake_acts::{joined, object},
    },
    open::{addresses, listed, with},
    *,
};
use iroha_model_base::state_path::StatePath;

const STORAGE: &str = "smart_contract_state";

fn filled(last_block: bool) -> Pair {
    let accounts = [old(1), old(5)];
    let accounts = accounts.each_ref().map(String::as_str);
    let mut pair = pair();
    pair.source = appointed(&pair.source, accounts, last_block, false);
    pair.target = appointed(&pair.target, accounts, last_block, true);
    pair
}

/// The refusal if a table of the converted State has this text.
fn found(pair: &Pair, name: &str, table: Option<&str>) -> Option<(u32, &'static str)> {
    let mut members = parts(&pair.target).unwrap();
    let text = members.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    assert!(world.remove(name).is_some(), "{name}");
    world.extend(table.map(|table| (name, Cow::Borrowed(table))));
    let world = joined(&world);
    members.insert("world", Cow::Owned(world));
    let rows = compare(&pair.source, &joined(&members), &pair.required, &pair.npos);
    rows.err().map(|refusal| (refusal.code, refusal.table))
}

#[test]
fn the_rows_of_the_offices_go_on_under_the_new_ids() {
    for last_block in [false, true] {
        let rows = run(&filled(last_block)).unwrap();
        assert_eq!(
            rows.lines[8..],
            [
                format!(
                    "Compared rows of the network in the same storage: {CARRIED}, among them 1 \
                     names and 1 claims of the faucet."
                ),
                "Compared storage providers: 1, with 1 signers, 1 capacities, 1 pins and 1 orders."
                    .to_owned(),
                "Compared programs of sponsors: 1, with 1 revisions, 1 vaults, 1 enrollments and \
                 1 counters."
                    .to_owned(),
                "Compared rules of guardians: 1, and open requests: 1. Sequence numbers of \
                 accounts: 1. Balances with metadata: 1."
                    .to_owned(),
                "Compared triggers: 0. Programs with a manifest: 0, and 0 of them got another \
                 program from the author."
                    .to_owned(),
            ]
        );
        // What stays behind does not count as compared.
        let keys = |before: bool| -> Vec<&str> {
            let rows = rows.archived.iter().filter(|row| row.undo == before);
            rows.map(|row| {
                assert_eq!((row.table, row.kept), (STORAGE, false));
                row.key.as_str()
            })
            .collect()
        };
        let (now, before) = (keys(false), keys(true));
        assert_eq!(now.len(), ENDED);
        assert_eq!(before.len(), if last_block { UNDONE } else { 0 });
        let proposals = now.iter().filter(|key| key.starts_with("multisig/"));
        let [proposal] = proposals.collect::<Vec<_>>()[..] else {
            panic!("{now:?}");
        };
        assert!(proposal.starts_with(&format!("multisig/proposal/{}/cdcd", old(1))));
        assert!(proposal.ends_with(" deadline_ms=99 approvals=1"));
        let kinds: BTreeSet<_> = now.iter().map(|key| key.split("ef").next()).collect();
        assert!(kinds.contains(&Some("sealed_tx_commitment_")));
        assert!(kinds.contains(&Some("da_ingest_quota_v1/authority/")));
    }
}

/// The converter takes every row of the reader, and both have the same list of rows for the
/// archive. A row that only one of them accepts would stop the cut, and some of these rows need
/// no permission.
#[test]
fn the_converter_and_the_reader_give_one_answer_for_the_rows_of_the_offices() {
    // The account of the contract is no account of this small State. The converter has a test of
    // its own for this row.
    const CONTRACT: &str = "asset_uid_reader_v1/";
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let addresses = addresses(&pair().source);
    for last_block in [false, true] {
        let pair = filled(last_block);
        let old = table_of(&pair.source, STORAGE);
        let images = parts(&old).unwrap();
        // The converter asks for the exact text of the old release, in the order of the paths.
        let [undo, now] = ["revert", "blocks"].map(|image| {
            let mut rows = parts(&images[image]).unwrap();
            rows.retain(|path, _| !path.starts_with(CONTRACT));
            joined(&rows)
        });
        let old = object([("revert", undo.as_str()), ("blocks", now.as_str())]);
        let source = with(&pair.source, STORAGE, Some(&old));

        let left = listed(&source, &addresses, asset_state::archived);
        let left: BTreeSet<_> = left.iter().map(convert::place).collect();
        let mut found = run(&pair).unwrap().archived;
        found.retain(|row| !row.key.starts_with("multisig/"));
        assert_eq!(left, found);

        let old: BTreeMap<String, Vec<u8>> = json::from_str(&now).unwrap();
        let old: BTreeMap<StatePath, _> = old
            .into_iter()
            .map(|(path, row)| (path.parse().unwrap(), row))
            .collect();
        let new = table_of(&pair.target, STORAGE);
        let new: BTreeMap<String, Vec<u8>> =
            json::from_str(&parts(&new).unwrap()["blocks"]).unwrap();
        let rows = old.iter().map(|(path, row)| (path, row.as_slice()));
        let mut rekey = Rekey::new(&addresses, rows).unwrap();
        let mut count = 0;
        for (path, row) in &old {
            // The rows of the holders have their rules in `asset_state`.
            let other = ["asset_", "sc/native/asset_fi", "multisig/"];
            if other.iter().any(|kind| path.as_ref().starts_with(kind))
                || rekey.stays(path, row).unwrap().is_some()
            {
                continue;
            }
            let (path, row) = rekey.row(path.clone(), row.clone()).unwrap();
            assert_eq!(new.get(&path.to_string()), Some(&row), "{path}");
            count += 1;
        }
        assert_eq!(count, CARRIED - HOLDERS);
    }
}

/// A row that ends has no place in the converted State, in neither of the images. Without its
/// line in the list nobody would know that it is gone.
#[test]
fn a_row_that_ends_with_the_cut_is_refused_in_the_converted_state() {
    let pair = filled(true);
    let [old, new] = [&pair.source, &pair.target].map(|state| table_of(state, STORAGE));
    let old = parts(&old).unwrap();
    let rows: BTreeMap<String, Vec<u8>> = json::from_str(&old["blocks"]).unwrap();
    let listed = run(&pair).unwrap().archived;
    let paths = listed.iter().filter(|row| {
        // The reader of the multisig rows is another one.
        !row.undo && !row.key.starts_with("multisig/")
    });
    let mut count = 0;
    for ArchivedRow { key: path, .. } in paths {
        let row = json::to_json(&rows[path]).unwrap();
        for table in [
            extended(&new, path, Some(&row), None),
            extended(&new, path, None, Some(&format!(r#"{{"value":{row}}}"#))),
        ] {
            assert_eq!(found(&pair, STORAGE, Some(&table)), Some((OPEN, STORAGE)));
        }
        count += 1;
    }
    assert_eq!(count, ENDED - 1);
}

/// The row that starts a daily limit names its rules by a digest. With the digest of the old
/// rules no payment of the asset would pass.
#[test]
fn a_daily_limit_starts_with_the_digest_of_its_new_rules() {
    let pair = filled(false);
    let rows = |state: &str| -> BTreeMap<String, Vec<u8>> {
        let table = table_of(state, STORAGE);
        json::from_str(&parts(&table).unwrap()["blocks"]).unwrap()
    };
    let (old, new) = (rows(&pair.source), rows(&pair.target));
    let row = |rows: &BTreeMap<String, Vec<u8>>, kind: &str| {
        let mut rows = rows.iter().filter(|(path, _)| path.starts_with(kind));
        rows.next().unwrap().1.clone()
    };
    for rows in [&old, &new] {
        let digest: [u8; 32] = Hash::new(row(rows, "retail_day_policy_v1/")).into();
        let start = row(rows, "retail_day_activation_v1/");
        assert!(start.windows(32).any(|part| part == digest));
    }
    assert_ne!(
        row(&old, "retail_day_activation_v1/"),
        row(&new, "retail_day_activation_v1/")
    );
}

/// Every single place of an account in every table.
#[test]
fn another_account_in_a_row_of_an_office_is_refused() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let pair = filled(true);
    let stranger = new(6);
    for table in OFFICES {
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
                let refused = found(&pair, table, Some(&other));
                assert_eq!(refused, Some((OPEN, table)), "{table}, byte {at}");
            }
        }
        let empty = r#"{"revert":{},"blocks":{}}"#;
        assert_eq!(found(&pair, table, Some(empty)), Some((OPEN, table)));
        assert_eq!(found(&pair, table, None), Some((FORM, table)));
    }
}

/// The owner of a declared capacity also stands inside an encoded value.
#[test]
fn a_declaration_with_the_old_owner_is_refused() {
    const TABLE: &str = "capacity_declarations";
    let pair = filled(false);
    let declaration = |state: &str| {
        let text = table_of(state, TABLE);
        let (_, rest) = text.split_once(r#""declaration":""#).unwrap();
        rest.split_once('"').unwrap().0.to_owned()
    };
    let (old, new) = (declaration(&pair.source), declaration(&pair.target));
    assert_ne!(old, new);
    let text = table_of(&pair.target, TABLE).replace(&new, &old);
    assert_eq!(found(&pair, TABLE, Some(&text)), Some((OPEN, TABLE)));
}

/// Each row of the storage is refused if it is missing, if it is the old row, and if its last
/// byte is another one.
#[test]
fn a_row_of_the_release_in_the_storage_is_compared_as_a_whole() {
    let pair = filled(false);
    let rows = |state: &str| -> BTreeMap<String, Vec<u8>> {
        let table = table_of(state, STORAGE);
        json::from_str(&parts(&table).unwrap()["blocks"]).unwrap()
    };
    let (old, new) = (rows(&pair.source), rows(&pair.target));
    assert_eq!((old.len(), new.len()), (CARRIED + ENDED, CARRIED));
    let refused = |rows: &BTreeMap<String, Vec<u8>>| {
        let text = format!(
            r#"{{"revert":{{}},"blocks":{}}}"#,
            json::to_json(rows).unwrap()
        );
        found(&pair, STORAGE, Some(&text))
    };
    assert_eq!(refused(&new), None);
    let differs = Some((OPEN, STORAGE));
    for path in new.keys() {
        let mut rows = new.clone();
        rows.remove(path);
        assert_eq!(refused(&rows), differs, "{path} is missing");
        let mut rows = new.clone();
        *rows.get_mut(path).unwrap().last_mut().unwrap() ^= 1;
        assert_eq!(refused(&rows), differs, "{path} differs");
        if let Some(row) = old.get(path).filter(|row| *row != &new[path]) {
            let mut rows = new.clone();
            rows.insert(path.clone(), row.clone());
            assert_eq!(refused(&rows), differs, "{path} is the old row");
        }
    }
    // A row that nobody would find again: its value is right, but it kept its old path.
    let gone: Vec<_> = new.keys().filter(|path| !old.contains_key(*path)).collect();
    assert_eq!(gone.len(), 11);
    for path in gone {
        let kind = path.split('/').next();
        let mut former = old.keys().filter(|old| !new.contains_key(*old));
        let former = former.find(|old| old.split('/').next() == kind);
        let mut rows = new.clone();
        let row = rows.remove(path).unwrap();
        rows.insert(former.unwrap().clone(), row);
        assert_eq!(refused(&rows), differs, "{path} is at its old place");
    }
}
