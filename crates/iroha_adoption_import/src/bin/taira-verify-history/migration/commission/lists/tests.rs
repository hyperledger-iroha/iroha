//! The form of a list, whatever its rows are, and the files beside the page.
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::account::AccountController;

const PART: Part = Part {
    title: "Some rows",
    rule: &["  The rule of these rows,", "  in two lines."],
    none: "  None. There is no such row.",
    some: "  THESE ROWS EXIST:",
    name: "some_rows",
    file: "some-rows.txt",
};
const NO_ROW: &str = "  No row names an account of the genesis or the paying account as its owner.";
/// The four accounts that the genesis registers as validators, in both public lanes.
const VALIDATORS: [&str; 4] = [
    "testuﾛ1NdtnﾎｸﾃJsFﾔGﾐhYQwvﾑXﾒKﾛmmﾘﾑヰﾔﾙTｶTaヰﾄTY9JGJ1LT",
    "testuﾛ1NｿPﾎﾌﾈwﾚeﾆdmgeﾑｸEｴfｾYWﾍhstkqwｵｸ7ｸ9QﾉVｳQMJVVU2",
    "testuﾛ1NﾑﾔE4RﾍmﾚBpSｻXｼgpｲｸﾊｼﾖEヰｿｱﾎQ2Kes3ｲｸCFｳﾘEG9CS7",
    "testuﾛ1PﾚﾜJsｦﾂｹNﾅyﾆﾀhｾvｶQh9aﾚeヱﾅnWｲﾒy8ｱｻﾓoﾄヰSpSE4LXA",
];

fn public_key(seed: u8) -> PublicKey {
    let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    pair.public_key().clone()
}

/// The old address of a synthetic account.
pub(in super::super) fn address(seed: u8) -> String {
    let controller = AccountController::single(public_key(seed));
    retired_literal(&predecessor_id_bytes(&controller).unwrap(), ADDRESS_PREFIX).unwrap()
}

/// Accounts of the genesis, and nobody who pays.
pub(in super::super) fn known(genesis: &[&str]) -> Known {
    Known {
        genesis: genesis
            .iter()
            .map(|owner| key(&decode_retired_literal(owner, ADDRESS_PREFIX).unwrap()).unwrap())
            .collect(),
        payers: BTreeSet::new(),
        supplied: BTreeSet::new(),
    }
}

/// The lines of a list that stand for a table and a reason.
pub(in super::super) fn groups_of(list: &List) -> Vec<String> {
    list.groups.concat()
}

fn row(line: &str, owner: &str) -> Row {
    Row {
        line: line.to_owned(),
        table: "a_table",
        reason: "a reason",
        owners: vec![owner.to_owned()],
        sum: None,
        named_by_others: false,
        kept: None,
    }
}

/// A row that anybody could make in this owner's name.
fn named(line: &str, owner: &str) -> Row {
    Row {
        named_by_others: true,
        ..row(line, owner)
    }
}

fn list(rows: Vec<Row>) -> List {
    List::new(&PART, rows).unwrap()
}

#[test]
fn an_empty_list_has_one_sentence_its_numbers_and_an_empty_file() {
    let list = list(Vec::new());
    assert_eq!(list.signed(), SignedList::default());
    assert_eq!(list.file(), ("some-rows.txt", b"".as_slice()));
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(
        list.page(&known(&[])),
        [
            PART.title,
            PART.rule[0],
            PART.rule[1],
            PART.none,
            &format!("  In numbers: some_rows=0 some_rows_sha256={empty}"),
            "  Complete list: some-rows.txt",
        ]
    );
}

#[test]
fn a_list_has_one_line_for_each_table_and_reason_and_a_digest_of_every_row() {
    let [a, b] = [address(5), address(6)];
    let stake = |line: &str, owner: &str, amount: u32| Row {
        table: "stakes",
        sum: Some(Quantity::from(amount)),
        ..row(line, owner)
    };
    let list = list(vec![
        stake("c", &a, 4),
        row("d", &a),
        stake("a", &a, 3),
        Row {
            reason: "another reason",
            owners: vec![a.clone(), b.clone()],
            ..row("b", &a)
        },
        stake("e", &b, 5),
    ]);
    let text = "a\nb\nc\nd\ne\n";
    assert_eq!(list.lines().collect::<Vec<_>>(), ["a", "b", "c", "d", "e"]);
    assert_eq!(list.file(), ("some-rows.txt", text.as_bytes()));
    let signed = SignedList {
        count: 5,
        sha256: sha(text.as_bytes()),
    };
    assert_eq!(list.signed(), signed);
    let digest = hex::encode(signed.sha256);
    assert_eq!(
        list.page(&known(&[]))[3..],
        [
            PART.some,
            "    table=a_table rows=1 owners=1 reason=\"a reason\"",
            "    table=a_table rows=1 owners=2 reason=\"another reason\"",
            "    table=stakes rows=3 owners=2 sum=12 reason=\"a reason\"",
            NO_ROW,
            &format!("  In numbers: some_rows=5 some_rows_sha256={digest}"),
            "  Complete list: some-rows.txt",
        ]
    );
    // The digest covers the end of each row, so no two lists share it.
    let joined = self::list(vec![
        row("ab", &a),
        row("c", &a),
        row("d", &a),
        row("e", &a),
    ]);
    assert_ne!(joined.signed().sha256, signed.sha256);
    let two = Row {
        line: "a\nb".to_owned(),
        ..row("", &a)
    };
    let said = List::new(&PART, vec![two]).err().unwrap().to_string();
    assert!(said.contains("more than one line"), "{said}");
}

/// Ruling 68, finding 44. The heading of a list is true for every row below it. A row that the
/// new State has too stands under another one, also if it has the same table and reason.
#[test]
fn a_row_that_the_new_state_keeps_never_stands_under_the_heading_of_the_list() {
    let a = address(5);
    let kept = |line: &str| Row {
        kept: Some(Kept::Row),
        ..row(line, &a)
    };
    let page = |rows: Vec<Row>| {
        let mut page = list(rows).page(&known(&[]));
        page.drain(..=PART.rule.len());
        page.truncate(page.len() - 3);
        page
    };
    let heading = "  THE NEW STATE HOLDS THESE ROWS TOO:";
    let count = |rows: usize| format!("    table=a_table rows={rows} owners=1 reason=\"a reason\"");
    assert_eq!(page(vec![row("a", &a)]), [PART.some, &count(1)]);
    assert_eq!(page(vec![kept("a")]), [heading, &count(1)]);
    assert_eq!(
        page(vec![kept("a"), row("b", &a), kept("c")]),
        [PART.some, &count(1), heading, &count(2)]
    );
}

/// Finding 49. The network itself wrote such a row, so it is not the row of one account without a
/// name.
#[test]
fn a_row_without_an_owner_is_counted_as_one_without_an_owner() {
    let nobody = |line: &str| Row {
        owners: Vec::new(),
        ..row(line, "")
    };
    let a = address(5);
    let groups = |rows: Vec<Row>| groups_of(&list(rows));
    assert_eq!(
        groups(vec![nobody("a"), nobody("b")]),
        ["    table=a_table rows=2 owners=0 without_owner=2 reason=\"a reason\""]
    );
    assert_eq!(
        groups(vec![nobody("a"), row("b", &a), row("c", &a)]),
        ["    table=a_table rows=3 owners=1 without_owner=1 reason=\"a reason\""]
    );
}

/// Ruling 73. A person looks at every contract with such rows, so the page counts them for each.
/// A stranger can deploy many contracts, and none of them hides one that runs after the cut.
#[test]
fn the_page_counts_the_unread_rows_of_each_contract_up_to_a_limit() {
    let owner = address(5);
    let unread = |line: &str, contract: &str| Row {
        kept: Some(Kept::Contract(contract.to_owned())),
        ..named(line, &owner)
    };
    let part = |rows: Vec<Row>, supplied: &[&str]| {
        let list = list(rows);
        let known = Known {
            supplied: supplied.iter().map(|name| (*name).to_owned()).collect(),
            ..known(&[])
        };
        let page = list.page(&known);
        let heading = "  ROWS OF A CONTRACT THAT NO RULE CAN CONVERT, for each contract:";
        let at = page.iter().position(|line| line == heading);
        let lines = at.map(|at| page[at + 1..page.len() - 3].to_vec());
        (list.contracts().collect::<Vec<_>>(), lines)
    };
    assert_eq!(part(vec![row("a", &owner)], &["one"]), (Vec::new(), None));
    let few = || vec![unread("a", "one"), unread("b", "two"), unread("c", "one")];
    let counted = ["contract=one rows=2", "contract=two rows=1"];
    let (all, lines) = part(few(), &[]);
    assert_eq!(all, counted);
    assert_eq!(lines.unwrap(), counted.map(|line| format!("    {line}")));
    let (all, lines) = part(few(), &["two", "three"]);
    assert_eq!(all, counted);
    assert_eq!(
        lines.unwrap(),
        [
            "    contract=two rows=1 (its author supplied a new program)",
            "    contract=one rows=2",
        ]
    );

    let mut many: Vec<_> = (0..NAMED + 6)
        .map(|index| unread(&format!("row {index:02}"), &format!("a{index:02}")))
        .collect();
    many.push(unread("the last row", "z"));
    let (all, lines) = part(many, &["z"]);
    assert_eq!(all.len(), NAMED + 7);
    let lines = lines.unwrap();
    assert_eq!(lines.len(), NAMED + 1);
    assert_eq!(
        [&lines[0], &lines[1], &lines[NAMED]],
        [
            "    contract=z rows=1 (its author supplied a new program)",
            "    contract=a00 rows=1",
            "    and 7 more contracts. Read them in the file.",
        ]
    );
}

/// Ruling 57. Ten thousand rows of strangers do not hide anything and do not make the page
/// longer. The rows of an account of the genesis stand on it one by one.
#[test]
fn ten_thousand_rows_of_strangers_make_no_page_longer() {
    let [validator, stranger] = [address(5), address(6)];
    let known = known(&[&validator]);
    let with = |count: usize| {
        let mut rows: Vec<_> = (0..count)
            .map(|index| row(&format!("row {index:05}"), &stranger))
            .collect();
        rows.push(row("the row of the validator", &validator));
        list(rows).page(&known)
    };
    let (few, many) = (with(2), with(10_000));
    assert_eq!(few.len(), many.len());
    let own = "    the row of the validator".to_owned();
    assert!(few.contains(&own) && many.contains(&own));
    assert!(!many.iter().any(|line| line.contains("row 00000")));
    let count = "    table=a_table rows=10001 owners=2 reason=\"a reason\"".to_owned();
    assert!(many.contains(&count));
}

/// Ruling 59. Anybody can name a validator as the host of a call. Such rows sort before every
/// other one here, and there are more of them than the page shows.
#[test]
fn a_stranger_cannot_push_the_own_row_of_a_validator_off_the_page() {
    let validator = address(5);
    let mut rows: Vec<_> = (0..30)
        .map(|index| named(&format!("a call {index:02}"), &validator))
        .collect();
    rows.push(row("the own row", &validator));
    rows.push(named("a call of nobody", &address(6)));
    let page = list(rows).page(&known(&[&validator]));
    let start = PART.rule.len() + 3;
    assert_eq!(
        page[start..start + 3],
        [
            "  THE ROWS OF THE ACCOUNTS OF THE GENESIS (the validators are among them) AND OF THE",
            "  ACCOUNT THAT PAYS FOR A+1 AND A+2, one by one:",
            "    the own row",
        ]
    );
    let shown = &page[start + 3..page.len() - 3];
    assert_eq!(shown.len(), NAMED);
    for (index, line) in shown.iter().enumerate() {
        let expected = format!("    a call {index:02} (named by somebody else)");
        assert_eq!(*line, expected);
    }
    assert_eq!(
        page[page.len() - 3],
        "    and 10 more of these rows. Read them in the file."
    );
}

/// The limit counts for each of the two groups alone, and it is exact.
#[test]
fn the_limit_of_rows_counts_for_each_group_alone() {
    let validator = address(5);
    let more = |own: usize, others: usize| {
        let own = (0..own).map(|index| row(&format!("own {index:02}"), &validator));
        let others = (0..others).map(|index| named(&format!("call {index:02}"), &validator));
        let page = list(own.chain(others).collect()).page(&known(&[&validator]));
        page.into_iter()
            .filter(|line| line.starts_with("    and "))
            .collect::<Vec<_>>()
    };
    let words = |count| format!("    and {count} more of these rows. Read them in the file.");
    assert!(more(NAMED, NAMED).is_empty());
    assert_eq!(more(NAMED + 1, NAMED), [words(1)]);
    assert_eq!(more(NAMED, NAMED + 2), [words(2)]);
    assert_eq!(more(NAMED + 3, NAMED + 4), [words(3), words(4)]);
}

/// Somebody can choose a name of any length, but only the file repeats all of it.
#[test]
fn a_long_row_is_cut_on_the_page_and_complete_in_the_file() {
    let validator = address(5);
    let page = |line: &str| {
        let list = list(vec![named(line, &validator)]);
        assert_eq!(list.file().1, format!("{line}\n").as_bytes());
        list.page(&known(&[&validator])).remove(PART.rule.len() + 5)
    };
    // These letters have three bytes each.
    let whole = "ﾛ".repeat(ROW_SIGNS);
    assert_eq!(
        page(&whole),
        format!("    {whole} (named by somebody else)")
    );
    assert_eq!(
        page(&format!("{whole}x")),
        format!("    {whole} (cut, read it in the file) (named by somebody else)")
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_accounts_of_the_genesis_and_the_payers_are_known_and_nobody_else() {
    // The payer has its new ID in the transactions and its old address in the rows.
    let payer = AccountId::new(public_key(5));
    let inputs = PrivateDirectory::open(crate::archive_fixture::directory()).unwrap();
    let known = Known::new(
        genesis_keys(&inputs).unwrap(),
        BTreeSet::from([payer]),
        BTreeSet::new(),
    );
    for validator in VALIDATORS {
        assert!(known.has(validator), "{validator}");
    }
    assert!(known.has(&address(5)));
    // An account that somebody registered later, and texts that are no address.
    assert!(!known.has("testuﾛ1NcjuGasVewZBoSｵTz3VﾚﾂjcruPﾁeﾎJﾈﾙﾔｽrﾕｾAzXD1JB2"));
    assert!(!known.has(&address(6)));
    assert!(!known.has("") && !known.has("test"));
}

/// `shasum` of the file gives the digest on the page, and only for the file with all rows.
#[test]
fn a_changed_missing_or_longer_list_file_is_refused() {
    use super::super::tests::{private, write};
    let (_tmp, folder) = private();
    let list = list(vec![row("one", &address(5)), row("two", &address(6))]);
    let page = list.page(&known(&[])).join("\n") + "\n";
    let (name, bytes) = list.file();
    let refused = |page: &str| {
        let said = check_folder(&folder, page, [&list]).unwrap_err();
        said.to_string()
    };
    assert!(refused(&page).contains(name), "a missing file");
    write(&folder, name, bytes);
    check_folder(&folder, &page, [&list]).unwrap();
    for wrong in ["one\ntwx\n", "one\n", "one\ntwo\nthree\n", "one\ntwo", ""] {
        write(&folder, name, wrong.as_bytes());
        assert!(refused(&page).contains("is not the list"), "{wrong}");
    }
    write(&folder, name, bytes);
    // The page is what a person reads. Another digest on it, no name, or two of them.
    let digest = hex::encode(list.signed().sha256);
    assert!(refused(&page.replace(&digest, &"0".repeat(64))).contains("is not the list"));
    for page in [
        page.replace(name, "another.txt"),
        page.replace("  In numbers: some_rows=", "  In numbers: other_rows="),
        page.repeat(2),
        String::new(),
    ] {
        assert!(refused(&page).contains("exactly once"), "{page}");
    }
    // An empty list has an empty file, and it must be there too.
    let none = self::list(Vec::new());
    let page = none.page(&known(&[])).join("\n");
    write(&folder, name, b"");
    check_folder(&folder, &page, [&none]).unwrap();
    std::fs::remove_file(folder.join(name)).unwrap();
    assert!(check_folder(&folder, &page, [&none]).is_err());
}
