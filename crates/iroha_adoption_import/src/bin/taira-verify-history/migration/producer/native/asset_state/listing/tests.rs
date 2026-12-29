//! The words for the operators, from small tables. All accounts are synthetic.
use super::*;
use crate::migration::producer::native::{inventory::fixture, reconstruct, stakes};
use std::borrow::Cow;

fn parts<'a>(tables: &[(&'a str, &'a str)]) -> Parts<'a> {
    let tables = tables.iter();
    tables
        .map(|(name, text)| (*name, Cow::Borrowed(*text)))
        .collect()
}

#[test]
fn the_accounts_that_pinned_something_come_from_both_images() {
    let table = r#"{"revert":{"a":{"value":{"submitted_by":"gone"}},"b":null},"blocks":{"b":{"submitted_by":"here"},"c":{"other":1}}}"#;
    let sources = Sources::read(&parts(&[("pin_manifests", table)])).unwrap();
    assert_eq!(
        sources.pinned,
        BTreeSet::from(["gone".to_owned(), "here".to_owned()])
    );
    assert_eq!(Sources::read(&Parts::new()).err(), Some(1621));
    let broken = parts(&[("pin_manifests", "{")]);
    assert_eq!(Sources::read(&broken).err(), Some(1621));
}

#[test]
fn a_refusal_names_the_first_rows_by_path_and_counts_the_others() {
    let rows = |count: u32| {
        let rows = (0..count).map(|n| (format!("future/{n:03}").parse().unwrap(), 1619));
        Failed::Rows(rows.collect())
    };
    let lines = rows(50).lines();
    assert_eq!(lines.len(), 50);
    assert_eq!(
        lines[0],
        "1619 in smart_contract_state, row future/000: nobody decided about this kind of row, \
         so the conversion needs a rule for it"
    );
    let lines = rows(53).lines();
    assert_eq!(lines.len(), 51);
    assert_eq!(
        lines[50],
        "3 more rows of smart_contract_state stop the conversion"
    );
    assert_eq!((rows(2).code(), rows(0).code()), (1619, 1129));
    let whole = Failed::from(1093);
    assert_eq!(whole.code(), 1093);
    assert_eq!(
        whole.lines(),
        ["1093 in smart_contract_state: the table is not the exact text of the original release"]
    );
}

#[test]
fn every_cause_that_needs_a_decision_has_its_own_words() {
    let other = Cause(1).to_string();
    assert_eq!(other, "the row is not in the form of the original release");
    let codes = [
        1093, 1095, 1097, 1099, 1103, 1127, 1128, 1129, 1600, 1612, 1619, 1620, 1621,
    ];
    let words: BTreeSet<String> = codes.iter().map(|code| Cause(*code).to_string()).collect();
    assert_eq!(words.len(), codes.len());
    assert!(!words.contains(&other));
}

#[test]
fn a_contract_is_known_by_the_digest_of_its_address_with_its_present_owner() {
    let row = |owner: &str| format!(r#"{{"lifecycle":{{"owner":{{"value":"{owner}"}}}}}}"#);
    let table = format!(
        r#"{{"revert":{{"one":{{"value":{}}},"two":null,"three":{{"value":{}}}}},"blocks":{{"one":{},"four":{{}}}}}}"#,
        row("before"),
        row("gone"),
        row("now")
    );
    let found = contracts(&parts(&[("contract_subject_bindings", &table)])).unwrap();
    let of = |name: &str| found.get(&hex::encode(Hash::new(name).as_ref())).cloned();
    let expected = |name: &str, owner: &str| Some((name.to_owned(), owner.to_owned()));
    assert_eq!(of("one"), expected("one", "now"));
    assert_eq!(of("three"), expected("three", "gone"));
    assert_eq!(of("four"), expected("four", ""));
    assert_eq!(contracts(&Parts::new()), Err(1103));
}

/// The rows of a contract that go on unread, and a row that stays in the archive, in one list.
#[test]
fn the_list_has_the_contract_and_its_owner_beside_each_unread_row() {
    let contract = hex::encode(Hash::new("contract-1").as_ref());
    let storage = format!(
        r#"{{"revert":{{"sc/{contract}/note":{{"value":[2]}},"sc/{contract}/started":null}},"blocks":{{"sc/00/note":[3],"sc/{contract}/note":[1],"sorafs_repair_task_v1_aa":[4]}}}}"#
    );
    let bindings =
        r#"{"revert":{},"blocks":{"contract-1":{"lifecycle":{"owner":{"value":"the owner"}}}}}"#;
    let source = fixture::pair().source;
    let mut state = reconstruct::parts(&source).unwrap();
    let text = state.remove("world").unwrap();
    let mut world = reconstruct::parts(&text).unwrap();
    let settled = stakes::settle(&mut state, &mut world, 12).unwrap();
    world.insert(TABLE, Cow::Borrowed(&storage));
    world.insert("contract_subject_bindings", Cow::Borrowed(bindings));
    let addresses = Addresses::new();
    let read = |world: &Parts<'_>| {
        archived(&Old {
            state: &state,
            world,
            addresses: &addresses,
            height: 12,
            settled: &settled,
        })
    };
    let rows = read(&world).unwrap();
    let short: Vec<_> = rows
        .iter()
        .map(|row| {
            assert_eq!((row.table, row.signed), (TABLE, false));
            (row.key.as_str(), row.owner.as_str(), row.undo, row.kept)
        })
        .collect();
    let note = format!("sc/{contract}/note");
    assert_eq!(
        short,
        [
            ("sc/00/note", "", false, true),
            (note.as_str(), "the owner", false, true),
            ("sorafs_repair_task_v1_aa", "", false, false),
            (note.as_str(), "the owner", true, true),
        ]
    );
    let details: Vec<_> = rows.iter().map(|row| row.detail.as_str()).collect();
    assert_eq!(
        details,
        [
            "contract=unknown",
            "contract=contract-1",
            "",
            "contract=contract-1"
        ]
    );
    assert_eq!(rows[0].sha256, Archived::digest("[3]"));
    assert_eq!(rows[3].sha256, Archived::digest("[2]"));
    // A table that the list needs, and a row without a decision.
    for (name, line) in [
        (TABLE, "1093 in "),
        ("pin_manifests", "1621 in "),
        ("contract_subject_bindings", "1103 in "),
    ] {
        let mut world = world.clone();
        world.remove(name).unwrap();
        let causes = read(&world).unwrap_err();
        assert_eq!(causes.len(), 1);
        assert!(causes[0].starts_with(line), "{causes:?}");
    }
    let unknown = r#"{"revert":{},"blocks":{"future/row":[1]}}"#;
    world.insert(TABLE, Cow::Borrowed(unknown));
    let causes = read(&world).unwrap_err();
    assert!(causes[0].starts_with("1619 in smart_contract_state, row future/row: "));
    let sources = Sources::default();
    assert_eq!(blocked(unknown, &addresses, &sources), causes);
    // Nothing here stops the conversion, so the refusal of such a State has another cause.
    assert_eq!(
        blocked(&storage, &addresses, &sources),
        Vec::<String>::new()
    );
}
