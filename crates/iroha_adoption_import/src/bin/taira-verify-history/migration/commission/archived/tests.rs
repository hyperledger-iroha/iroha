//! The two lists of rows that stay in the archive only, made from complete texts of an old State.
use super::{
    super::{
        lists::tests::{address, groups_of, known},
        sha,
    },
    *,
};
use crate::migration::producer::native::inventory::{self, fixture::pair};
use iroha_adoption_import::{PredecessorDerivation, retired_literal, taira_cut::ADDRESS_PREFIX};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::{AccountDetails, AccountId, protocol_domains::CONTRACT_SUBJECT},
    smart_contract::{ContractAddress, ContractLifecycleControlV1},
};
use std::{fs, path::Path};

const HEIGHT: u64 = 12;
const CAPTURED: u64 = 22_508;

fn once(source: &str, old: &str, new: &str) -> String {
    assert_eq!(source.matches(old).count(), 1, "{old}");
    source.replacen(old, new, 1)
}

/// The State of the comparison tests, in which nobody left anything. `filled` gives the present
/// rows of some tables.
fn state(filled: &[(&str, &str)]) -> String {
    let empty = pair().source;
    filled.iter().fold(empty, |state, (name, rows)| {
        with_table(&state, name, "", rows)
    })
}

fn table(name: &str, rows: &str) -> String {
    images(name, "", rows)
}

fn images(name: &str, undo: &str, rows: &str) -> String {
    format!(r#""{name}":{{"revert":{{{undo}}},"blocks":{{{rows}}}}}"#)
}

/// Fill one table that is empty or absent.
fn with_table(state: &str, name: &str, undo: &str, rows: &str) -> String {
    let (empty, filled) = (table(name, ""), images(name, undo, rows));
    if state.contains(&empty) {
        return once(state, &empty, &filled);
    }
    assert!(!state.contains(&format!("\"{name}\":")), "{name}");
    let world = r#""world":{"#;
    once(state, world, &format!("{world}{filled},"))
}

/// The title, the rule, one sentence in the place of the rows, the numbers and the file.
fn says_none(list: &List, part: &Part) {
    let page = list.page(&known(&[]));
    let (rule, name) = (part.rule.len(), part.name);
    assert_eq!(page[0], part.title);
    assert_eq!(page[1..=rule], *part.rule);
    assert_eq!(page[rule + 1], part.none);
    assert!(part.none.starts_with("  None. "));
    let digest = hex::encode(sha(b""));
    let numbers = format!("  In numbers: {name}=0 {name}_sha256={digest}");
    assert_eq!(page[rule + 2], numbers);
    assert_eq!(page[rule + 3], format!("  Complete list: {}", part.file));
    assert_eq!(page.len(), rule + 4);
}

#[test]
fn the_page_says_in_plain_words_that_no_proposal_and_no_row_is_left() {
    let none = proposal_list(&["archived_proposals=0".to_owned()], r#"{"blocks":{}}"#);
    says_none(&none.unwrap(), &PROPOSALS);
    says_none(&rows(&state(&[]), HEIGHT).unwrap().list, &ROWS);
}

/// What `convert-state` prints for these IDs, and their rows in the old State.
fn proposed(rows: &[(&str, &str, &str)]) -> (Vec<String>, String) {
    let mut found: Vec<_> = rows
        .iter()
        .map(|(id, ..)| format!("archived_proposal={}", id.repeat(32)))
        .collect();
    found.push(format!("archived_proposals={}", rows.len()));
    let stored = rows.iter().map(|(id, proposer, kind)| {
        let id = id.repeat(32).to_ascii_uppercase();
        format!(
            r#""{id}":{{"proposer":"{proposer}","kind":{{"kind":"{kind}","payload":{{}}}},"created_height":7,"status":"Proposed"}}"#
        )
    });
    let stored = stored.collect::<Vec<_>>().join(",");
    (found, format!(r#"{{"revert":{{}},"blocks":{{{stored}}}}}"#))
}

#[test]
fn the_list_names_each_proposal_with_its_author() {
    let [first, second] = [address(5), address(6)];
    let ids = [
        ("a3", first.as_str(), "RuntimeUpgrade"),
        ("27", second.as_str(), "DeployContract"),
    ];
    let (found, stored) = proposed(&ids);
    let list = proposal_list(&found, &stored).unwrap();
    let line = |id: &str, proposer: &str, kind: &str| {
        let id = id.repeat(32);
        format!("archived_proposal={id} proposer=\"{proposer}\" kind={kind} created_height=7")
    };
    let [a, b] = ids.map(|(id, proposer, kind)| line(id, proposer, kind));
    assert_eq!(list.lines().collect::<Vec<_>>(), [&b, &a]);
    let words = "    table=governance_proposals rows=2 owners=2 reason=\"never took effect\"";
    assert_eq!(groups_of(&list), [words]);
    // The author signed for his proposal, so his row stands before every other one.
    let page = list.page(&known(&[&first]));
    assert_eq!(page[1..=PROPOSALS.rule.len()], *PROPOSALS.rule);
    assert_eq!(page[PROPOSALS.rule.len() + 1], PROPOSALS.some);
    assert!(page.contains(&format!("    {a}")) && !page.contains(&format!("    {b}")));
    assert!(!page.iter().any(|line| line.contains("None.")));

    // Another number, a proposal without its row, and a row that cannot be read.
    let refused = |found: &[String], stored: &str| proposal_list(found, stored).is_err();
    let [one, two, count]: [String; 3] = found.try_into().unwrap();
    let none = "archived_proposals=0".to_owned();
    for found in [
        vec![],
        vec![one.clone()],
        vec![count.clone()],
        vec![one.clone(), none],
        vec![one.clone(), count.clone()],
    ] {
        assert!(refused(&found, &stored), "{found:?}");
    }
    let found = [one, two, count];
    assert!(!refused(&found, &stored));
    for (old, new) in [
        (&*"A3".repeat(32), &*"A4".repeat(32)),
        ("\"proposer\"", "\"author\""),
        ("\"created_height\"", "\"height\""),
        ("{\"kind\"", "{\"name\""),
    ] {
        assert!(stored.contains(old), "{old}");
        assert!(refused(&found, &stored.replace(old, new)), "{old}");
    }
}

/// An upload of `who`, an upload whose key wants to look like more lines, and a call with this
/// host in both images of its domain.
fn busy(who: &str) -> String {
    let upload = format!("{who}|0|{}", "ab".repeat(32));
    let uploads = format!(r#""{upload}":{{}},"x\"\n    archived_row|0":{{}}"#);
    let source = state(&[("contract_code_uploads", uploads.as_str())]);
    let quiet = r#""id":"branch.bank","logo":null,"metadata":{}"#;
    let call = format!(r#"{{"kaigi__daily":{{"host":"{who}"}}}}"#);
    assert_eq!(source.matches(quiet).count(), 2);
    source.replace(quiet, &quiet.replace("{}", &call))
}

/// The lists of a State with two proposals and five rows, for a complete page. Some of them
/// belong to `who`, and one is a program without a manifest.
pub(in super::super) fn example(who: &str) -> [List; 2] {
    let stranger = address(9);
    let (found, stored) = proposed(&[
        ("13", who, "RuntimeUpgrade"),
        ("a7", stranger.as_str(), "DeployContract"),
    ]);
    let program = format!(r#""0|{}":[1,2,3]"#, "ab".repeat(32));
    let source = with_table(&busy(who), "contract_code", "", &program);
    [
        proposal_list(&found, &stored).unwrap(),
        rows(&source, HEIGHT).unwrap().list,
    ]
}

/// The list of a State in which these contracts hold rows that no rule can convert, and a
/// stranger left an upload. Each contract has its number of rows after A. If the flag is set, A
/// changed its first row.
pub(in super::super) fn unread(contracts: &[(ContractAddress, usize, bool)]) -> List {
    // Account 1 is an ordinary registered account in both images of pair(). The predecessor
    // stored its old address as both the deployer and the owner of each direct deployment.
    let key = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
    let owner = AccountId::new(key.public_key().clone());
    let control = ContractLifecycleControlV1::direct(owner.clone());
    let lifecycle = json::to_json(&control).unwrap().replace(
        &json::to_json(&owner).unwrap(),
        &json::to_json(&address(1)).unwrap(),
    );
    let mut subjects = BTreeSet::new();
    let mut bound = BTreeSet::new();
    let [mut present, mut before] = [BTreeSet::new(), BTreeSet::new()];
    for (address, count, changed) in contracts {
        let subject = PredecessorDerivation::ContractSubject(address.clone());
        let subject =
            retired_literal(&subject.retired_id(CONTRACT_SUBJECT), ADDRESS_PREFIX).unwrap();
        bound.insert(format!(
            r#""{address}":{{"subject":"{subject}","lifecycle":{lifecycle}}}"#
        ));
        assert!(subjects.insert(subject));
        let path = format!("sc/{}", hex::encode(Hash::new(address.as_str()).as_ref()));
        present.extend((0..*count).map(|note| format!(r#""{path}/Note{note}":[1,2,3]"#)));
        before.extend(changed.then(|| format!(r#""{path}/Note0":{{"value":[4]}}"#)));
    }
    let [bound, present, before] =
        [bound, present, before].map(|rows| rows.into_iter().collect::<Vec<_>>().join(","));
    let source = state(&[
        ("contract_code_uploads", r#""x|0":{}"#),
        ("contract_subject_bindings", &bound),
    ]);
    // Each binding must name an actual non-signing account in both images. Keep the original
    // undo table unchanged, since all these contracts already existed before A.
    let outer = parts(&source).unwrap();
    let world = parts(&outer["world"]).unwrap();
    let accounts = parts(&world["accounts"]).unwrap();
    let current = &accounts["blocks"];
    let Value::Object(mut registered) = json::from_str(current).unwrap() else {
        panic!("expected the account table");
    };
    for subject in subjects {
        let details = AccountDetails::new(Default::default(), None, None, Vec::new());
        assert!(
            registered
                .insert(subject, json::to_value(&details).unwrap())
                .is_none()
        );
    }
    let updated = json::to_json(&Value::Object(registered)).unwrap();
    let source = once(&source, current, &updated);
    let source = with_table(&source, "smart_contract_state", &before, &present);
    rows(&source, HEIGHT).unwrap().list
}

#[test]
fn the_list_names_each_row_with_its_owner_and_its_digest() {
    let who = address(5);
    let list = rows(&busy(&who), HEIGHT).unwrap().list;
    let upload = format!("{who}|0|{}", "ab".repeat(32));
    let call = format!(r#"{{"host":"{who}"}}"#);
    let line = |table: &str, key: &str, owner: &str, image: &str, row: &str| {
        format!(
            "archived_row table={table} key=\"{key}\" owner=\"{owner}\" image={image} \
             sha256={} reason=\"",
            hex::encode(sha(row.as_bytes()))
        )
    };
    let table = "contract_code_uploads";
    let odd = r#"x\"\n    archived_row"#;
    let mut expected = [
        line("domains", "branch.bank/kaigi__daily", &who, "before", &call),
        line(
            "domains",
            "branch.bank/kaigi__daily",
            &who,
            "present",
            &call,
        ),
        line(table, &upload, &who, "present", "{}"),
        line(table, &format!("{odd}|0"), odd, "present", "{}"),
    ];
    expected.sort_unstable();
    let shown: Vec<_> = list.lines().collect();
    assert_eq!(shown.len(), expected.len(), "{shown:?}");
    for (shown, expected) in shown.iter().zip(&expected) {
        assert!(shown.starts_with(expected.as_str()), "{shown}");
        assert!(!shown.contains('\n'));
    }
    // A text that is no address counts as an owner too. It gets no line of its own.
    assert_eq!(groups_of(&list).len(), 2);
    assert!(groups_of(&list)[0].starts_with("    table=contract_code_uploads rows=2 owners=2 "));
    assert!(groups_of(&list)[1].starts_with("    table=domains rows=2 owners=1 "));

    // His own upload comes first, then the calls. Whoever held the domain wrote him into them.
    let page = list.page(&known(&[&who]));
    let start = ROWS.rule.len() + 1;
    assert_eq!(page[1..start], *ROWS.rule);
    assert_eq!(page[start], ROWS.some);
    let own: Vec<_> = shown.iter().filter(|line| line.contains(&upload)).collect();
    let calls: Vec<_> = shown.iter().filter(|line| line.contains("kaigi")).collect();
    assert_eq!((own.len(), calls.len()), (1, 2));
    let end = " (named by somebody else)";
    assert_eq!(
        page[start + 5..page.len() - 2],
        [
            format!("    {}", own[0]),
            format!("    {}{end}", calls[0]),
            format!("    {}{end}", calls[1]),
        ]
    );
    let numbers = "  In numbers: archived_rows=4 archived_rows_sha256=";
    assert!(page[page.len() - 2].starts_with(numbers));
    assert!(!page.iter().any(|line| line.contains("None.")));
}

/// Ruling 57. An upload costs a stranger almost nothing. The reason of a row is a fixed text, so
/// ten thousand uploads change three numbers on the page and no more.
#[test]
fn ten_thousand_rows_give_a_page_as_long_as_two_rows() {
    let strangers = [21, 22, 23].map(address);
    let with = |count: usize| {
        let uploads: Vec<_> = (0..count)
            .map(|index| format!(r#""{}|{index}|<U+7530>":{{}}"#, strangers[index % 3]))
            .collect();
        let uploads = uploads.join(",");
        let source = state(&[("contract_code_uploads", uploads.as_str())]);
        rows(&source, HEIGHT).unwrap().list
    };
    let (few, many) = (with(2), with(10_000));
    assert_eq!(many.signed().count, 10_000);
    assert_eq!(many.file().1.split(|byte| *byte == b'\n').count(), 10_001);
    let [few, many] = [&few, &many].map(|list| list.page(&known(&[])));
    assert_eq!(few.len(), many.len());
    let changed = few.iter().zip(&many).filter(|(few, many)| few != many);
    // The line of the table with both of its numbers, and the line with the digest.
    assert_eq!(changed.count(), 2);
    assert!(!many.iter().any(|line| line.contains("<U+7530>")));
}

/// Finding 43. Any account of the old network could store a program without a manifest for the
/// fee alone. It must not stop the cut, and the page counts it. The comparison of both States has
/// a rule of its own for these rows and finds the same ones.
#[test]
fn a_program_without_a_manifest_is_on_the_page_as_a_row_without_an_owner() {
    let program = format!("0|{}", "ab".repeat(32));
    let row = "[1,2,3]";
    let present = format!(r#""{program}":{row}"#);
    let new = format!(r#""{program}":null"#);
    let ended = format!(r#""{program}":{{"value":{row}}}"#);
    let cases = [
        // The row is in both images, or only after A, or only before it.
        ("both", "", present.as_str(), "present"),
        ("after", new.as_str(), present.as_str(), "present"),
        ("before", ended.as_str(), "", "before"),
    ];
    let tables = |state: &str, undo: &str, rows: &str| {
        let state = with_table(state, "contract_code", undo, rows);
        with_table(&state, "contract_manifests", "", "")
    };
    let pair = pair();
    let target = tables(&pair.target, "", "");
    for (name, undo, present, image) in cases {
        let source = tables(&pair.source, undo, present);
        let left = rows(&source, HEIGHT).unwrap();
        let lines: Vec<_> = left.list.lines().collect();
        let [line] = lines[..] else {
            panic!("{name}: {lines:?}");
        };
        let start = format!(
            "archived_row table=contract_code key=\"{program}\" owner=\"\" image={image} \
             sha256={} reason=\"",
            hex::encode(sha(row.as_bytes()))
        );
        assert!(line.starts_with(&start), "{name}: {line}");
        let page = left.list.page(&known(&[]));
        let at = page.iter().position(|line| line == ROWS.some).unwrap();
        let counted = "    table=contract_code rows=1 owners=0 without_owner=1 reason=\"";
        assert!(page[at + 1].starts_with(counted), "{name}: {page:?}");

        let compared = inventory::compare(&source, &target, &pair.required, &pair.npos).unwrap();
        left.same_as(&compared.archived).unwrap();
    }
}

/// A row as the converter hands it on.
fn found(table: &'static str, line: &str) -> convert::ArchivedRow {
    convert::ArchivedRow {
        line: line.to_owned(),
        table,
        owner: address(5),
        reason: "a synthetic reason",
        signed: false,
        kept: false,
        detail: String::new(),
        place: ArchivedRow {
            table,
            key: line.to_owned(),
            undo: false,
            sha256: String::new(),
            kept: false,
            contract: String::new(),
        },
    }
}

/// The same row, and the new State has it too. A row of a contract has its address.
fn stays(row: convert::ArchivedRow, contract: &str) -> convert::ArchivedRow {
    let detail = match contract {
        "" => String::new(),
        address => format!("contract={address}"),
    };
    let place = ArchivedRow {
        kept: true,
        contract: contract.to_owned(),
        ..row.place.clone()
    };
    convert::ArchivedRow {
        kept: true,
        detail,
        place,
        ..row
    }
}

fn numbers(number: usize, rows: &str) -> String {
    let digest = hex::encode(sha(rows.as_bytes()));
    format!("archived_rows={number} archived_rows_sha256={digest}")
}

/// The list of these rows, with the numbers that `convert-state` prints for them.
fn listed(rows: Vec<convert::ArchivedRow>) -> Rows {
    let mut lines: Vec<_> = rows.iter().map(|row| row.line.clone() + "\n").collect();
    lines.sort_unstable();
    let numbers = numbers(lines.len(), &lines.concat());
    row_list(rows, &numbers).unwrap()
}

#[test]
fn a_number_or_a_digest_that_does_not_fit_its_rows_is_refused() {
    let row = |line: &str| found("nfts", line);
    assert!(row_list(vec![row("one")], &numbers(1, "one\n")).is_ok());
    // Two lines about one row of the old State.
    let twice = |place: &str| {
        let mut two = row("two");
        two.place.key = place.to_owned();
        row_list(vec![row("one"), two], &numbers(2, "one\ntwo\n"))
    };
    assert!(twice("two").is_ok());
    assert!(twice("one").is_err());
    for (rows, numbers) in [
        (vec![], numbers(1, "one\n")),
        (vec![row("one")], numbers(0, "")),
        (vec![row("one")], numbers(2, "one\n")),
        (vec![row("one")], numbers(1, "another\n")),
        (vec![row("one")], String::new()),
    ] {
        assert!(row_list(rows, &numbers).is_err(), "{numbers}");
    }
}

/// Rulings 59, 68 and 73. The converter says for each row whether its owner signed for it, whether
/// the new State has it too, and to which contract it belongs. The page only sorts them by it.
#[test]
fn what_the_converter_says_about_a_row_decides_where_it_stands() {
    let committee = convert::ArchivedRow {
        owner: String::new(),
        ..stays(found("validator_committee_transitions", "3 committee"), "")
    };
    let unread = |line: &str| stays(found("smart_contract_state", line), "tairac1one");
    let signed = convert::ArchivedRow {
        signed: true,
        ..found("nfts", "2 signed")
    };
    let list = listed(vec![
        found("nfts", "1 named"),
        signed,
        committee,
        unread("4 unread"),
        unread("5 unread"),
    ])
    .list;
    let page = list.page(&known(&[&address(5)]));
    let reason = "reason=\"a synthetic reason\"";
    let named = " (named by somebody else)";
    let (start, end) = (ROWS.rule.len() + 1, page.len() - 2);
    assert_eq!(
        page[start..end],
        [
            ROWS.some.to_owned(),
            format!("    table=nfts rows=2 owners=1 {reason}"),
            "  THE NEW STATE HOLDS THESE ROWS TOO:".to_owned(),
            format!("    table=smart_contract_state rows=2 owners=1 {reason}"),
            format!(
                "    table=validator_committee_transitions rows=1 owners=0 without_owner=1 {reason}"
            ),
            "  ROWS OF A CONTRACT THAT NO RULE CAN CONVERT, for each contract:".to_owned(),
            "    contract=tairac1one rows=2".to_owned(),
            "  THE ROWS OF THE ACCOUNTS OF THE GENESIS (the validators are among them) AND OF THE"
                .to_owned(),
            "  ACCOUNT THAT PAYS FOR A+1 AND A+2, one by one:".to_owned(),
            "    2 signed".to_owned(),
            format!("    1 named{named}"),
            format!("    4 unread{named}"),
            format!("    5 unread{named}"),
        ]
    );
}

/// Ruling 62. The page and the converter use the same function, so an error in it would be in
/// both. The comparison of the two States is other code, and its rows must be the same.
#[test]
fn a_row_that_only_the_page_or_only_the_comparison_has_is_named() {
    let at = |table, key: &str, undo| {
        let mut row = found(table, key);
        row.place.undo = undo;
        row
    };
    let rows = listed(vec![
        at("triggers", "time/one", false),
        at("triggers", "data/two", true),
        at("nfts", "time/three", false),
    ]);
    // The choices of operation 2 leave out exactly the present triggers.
    assert_eq!(rows.triggers(), BTreeSet::from(["time/one".to_owned()]));

    let mut other = rows.places.clone();
    rows.same_as(&other).unwrap();
    let refused = |found: &BTreeSet<_>| rows.same_as(found).unwrap_err().to_string();
    let two = at("triggers", "data/two", true).place;
    assert!(other.remove(&two));
    let said = refused(&other);
    assert!(
        said.contains("this page has 3 rows")
            && said.contains("found 2.")
            && said.ends_with(
                "table=triggers key=\"data/two\" image=before also_in_the_new_state=no contract=\"\""
            ),
        "{said}"
    );
    // The same number of rows, but one of them has another text.
    let sha256 = "00".to_owned();
    other.insert(ArchivedRow { sha256, ..two });
    assert!(refused(&other).contains("found 3."));
}

/// Finding 54. The converter alone must not decide under which heading a row stands, or beside
/// which contract. The comparison has to find the same, and the printed line has to say it.
#[test]
fn a_row_under_another_heading_or_beside_another_contract_is_refused() {
    let form = |number: usize| {
        let gone = found("smart_contract_state", "row");
        match number {
            0 => gone,
            1 => stays(gone, ""),
            2 => stays(gone, "one"),
            _ => stays(gone, "two"),
        }
    };
    for own in 0..4 {
        for other in 0..4 {
            // What the page says, against what the comparison of both States found.
            let compared = BTreeSet::from([form(other).place]);
            let same = listed(vec![form(own)]).same_as(&compared);
            assert_eq!(same.is_ok(), own == other, "{own} {other}");
            // What the line says, against the place that is compared.
            let mixed = convert::ArchivedRow {
                place: form(other).place,
                ..form(own)
            };
            let list = row_list(vec![mixed], &numbers(1, "row\n"));
            assert_eq!(list.is_ok(), own == other, "{own} {other}");
        }
    }
    let said = listed(vec![form(2)]).same_as(&BTreeSet::from([form(0).place]));
    let said = said.unwrap_err().to_string();
    assert!(
        said.contains("page has 1 rows") && said.contains("found 1."),
        "{said}"
    );
}

/// "None" may only stand where this seat has looked.
#[test]
fn a_state_that_cannot_be_read_or_converted_gives_no_list() {
    let error = |list: Result<List>| list.err().unwrap().to_string();
    let rows = |source: &str, height| rows(source, height).map(|rows| rows.list);
    // The shared State has no bridge and no Parliament.
    let text = error(proposals(&pair().source, HEIGHT));
    assert_eq!(text, "the snapshot has no bridge");
    // One table is missing.
    let uploads = "\"contract_code_uploads\":";
    let source = once(&pair().source, uploads, "\"another_table\":");
    assert_eq!(error(rows(&source, HEIGHT)), "open_rows_refused=1770");
    // A row that stops the conversion is named. It is not in the list.
    let source = state(&[("nfts", r#""coin$x":{"owned_by":5}"#)]);
    let text = error(rows(&source, HEIGHT));
    assert!(
        text.starts_with("open_rows_refused=1773 in nfts, row coin$x: "),
        "{text}"
    );
}

/// The State at 22,508 leaves nothing behind. Then somebody proposes something and starts an
/// upload. Only this State has Parliament stores that can be closed. `TAIRA_REAL_STATE` is the
/// folder with one file for each member of the State.
#[test]
#[ignore = "needs TAIRA_REAL_STATE"]
fn the_captured_state_at_22508_leaves_nothing_until_somebody_acts() {
    let folder = std::env::var("TAIRA_REAL_STATE").expect("set TAIRA_REAL_STATE");
    let source = captured(Path::new(&folder));
    says_none(&proposals(&source, CAPTURED).unwrap(), &PROPOSALS);
    says_none(&rows(&source, CAPTURED).unwrap().list, &ROWS);

    let who = address(7);
    let id = "11".repeat(32);
    let kind = r#"{"kind":"RuntimeUpgrade","payload":{}}"#;
    let proposal = format!(
        r#"{{"proposer":"{who}","kind":{kind},"created_height":{CAPTURED},"status":"Proposed"}}"#
    );
    let decided = r#""governance_proposals":{"revert":{},"blocks":{"#;
    let source = once(&source, decided, &format!(r#"{decided}"{id}":{proposal},"#));
    let uploads = "contract_code_uploads";
    let upload = table(uploads, &format!(r#""{who}|0|00":{{}}"#));
    let source = once(&source, &table(uploads, ""), &upload);

    let found = proposals(&source, CAPTURED).unwrap();
    let line = format!(
        "archived_proposal={id} proposer=\"{who}\" kind=RuntimeUpgrade created_height={CAPTURED}"
    );
    assert_eq!(found.lines().collect::<Vec<_>>(), [line]);
    let found = rows(&source, CAPTURED).unwrap().list;
    assert_eq!(found.signed().count, 1);
    assert!(found.lines().all(|line| line.contains(&who)));
}

/// One text of all members. The storage of the contracts alone has 159 MB, and the list reads it.
fn captured(folder: &Path) -> String {
    let [mut world, mut state] = [Vec::new(), Vec::new()];
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let file = path.file_name().unwrap().to_str().unwrap();
        let Some(name) = file.strip_suffix(".json") else {
            continue;
        };
        let (scope, name) = name.split_once('.').unwrap();
        let members = match scope {
            "world" => &mut world,
            "state" => &mut state,
            other => panic!("another member: {other}"),
        };
        let text = fs::read_to_string(&path).unwrap();
        members.push(format!(r#""{name}":{}"#, text.trim()));
    }
    format!(r#"{{"world":{{{}}},{}}}"#, world.join(","), state.join(","))
}
