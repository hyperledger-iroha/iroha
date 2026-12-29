//! Triggers, the work of Parliament and stored programs, in both States.

use super::{
    super::{
        super::{owners, triggers},
        work_acts::{EMPTY, Row, ended, no_trigger, with_triggers, worked},
    },
    open::{everything_left, found, with},
    *,
};
use iroha_data_model::{smart_contract::ContractArtifactId, transaction::executable};

const TRIGGERS: &str = "triggers";
const CODES: &str = "contract_code";
const MANIFESTS: &str = "contract_manifests";
const PARLIAMENT: [&str; 4] = [
    "parliament_anonymous_attempts",
    "parliament_anonymous_boards",
    "parliament_anonymous_registrations",
    "parliament_anonymous_due",
];

/// The tables after the acts. `accounts` are those of the trigger.
fn acted(state: &str, accounts: [u8; 2], last_block: bool, converted: bool) -> String {
    let accounts = accounts.map(old);
    let members = parts(state).unwrap();
    let mut world = parts(&members["world"]).unwrap();
    let accounts = accounts.each_ref().map(String::as_str);
    worked(&mut world, accounts, last_block, converted);
    let mut acted = state.to_owned();
    for name in [TRIGGERS, CODES].into_iter().chain(PARLIAMENT) {
        acted = with(&acted, name, Some(&world[name]));
    }
    acted
}

fn filled(last_block: bool) -> Pair {
    let mut pair = pair();
    pair.source = acted(&pair.source, [1, 5], last_block, false);
    pair.target = acted(&pair.target, [1, 5], last_block, true);
    pair
}

/// The pair with one more row in the triggers of the old State.
fn beside(row: Row<'_>, index: &str) -> Pair {
    let mut pair = pair();
    let id = row.1;
    let kind = Some(index.to_owned());
    let table = with_triggers(&no_trigger(), &[row, ("ids", id, kind, None)], false);
    pair.source = with(&pair.source, TRIGGERS, Some(&table));
    pair
}

/// A trigger with a program of its own.
fn heavy(metadata: &str) -> String {
    format!(
        r#"{{"executable":{{"Ivm":"any"}},"repeats":{{"Indefinitely":null}},"authority":"{}","filter":"PreCommit","retry_policy":null,"retry_state":null,"metadata":{metadata}}}"#,
        old(1)
    )
}

#[test]
fn a_trigger_goes_on_and_the_other_work_is_in_the_list() {
    for last_block in [false, true] {
        let rows = run(&filled(last_block)).unwrap();
        assert_eq!(
            rows.lines[12],
            "Compared triggers: 1. Programs with a manifest: 0, and 0 of them got another \
             program from the author."
        );
        let undo = rows.archived.iter().filter(|row| row.undo);
        assert_eq!([rows.archived.len(), undo.count()], ended(last_block));
    }
}

/// A trigger first registered in A has an explicit null undo row in both stores.
/// Omitting that row would make the trigger appear to exist before A as well.
#[test]
fn a_new_trigger_requires_its_null_undo_row() {
    let mut pair = filled(false);
    let added = |state: &str| {
        let rows =
            ["data_triggers", "ids"].map(|store| (store, "zz_goes", None, Some("null".to_owned())));
        with_triggers(&table_of(state, TRIGGERS), &rows, true)
    };
    let source = added(&pair.source);
    pair.source = with(&pair.source, TRIGGERS, Some(&source));
    assert_eq!(refused(&pair), Some((OPEN, TRIGGERS)));
    let target = added(&pair.target);
    pair.target = with(&pair.target, TRIGGERS, Some(&target));
    run(&pair).unwrap();
}

/// Each place of an account in the selector, in the instruction and in the metadata.
#[test]
fn another_account_in_a_trigger_is_refused() {
    let pair = filled(true);
    let differs = Some((OPEN, TRIGGERS));
    let ours = table_of(&pair.target, TRIGGERS);
    let theirs = table_of(&pair.source, TRIGGERS);
    for accounts in [[6, 5], [1, 6]] {
        let other = acted(&super::pair().target, accounts, true, true);
        let other = table_of(&other, TRIGGERS);
        assert_eq!(found(&pair, TRIGGERS, Some(&other)), differs);
    }
    // The selector and the instruction with the old accounts, after A and before A.
    let member = |table: &str, from: &str, to: &str| {
        let (_, rest) = table.split_once(from).unwrap();
        rest.split_once(to).unwrap().0.to_owned()
    };
    for (from, to) in [(r#""filter":""#, "\""), (r#""Instructions":[""#, "\"")] {
        let [old, new] = [&theirs, &ours].map(|table| member(table, from, to));
        assert_ne!(old, new);
        for (at, _) in ours.match_indices(&new) {
            let mut other = ours.clone();
            other.replace_range(at..at + new.len(), &old);
            assert_eq!(found(&pair, TRIGGERS, Some(&other)), differs, "{from}");
        }
    }
    for (from, to) in [
        (new(1), new(6)),
        (new(5), new(6)),
        (r#"{"Indefinitely":null}"#.into(), r#"{"Exactly":1}"#.into()),
        (old(1), new(1)),
    ] {
        let other = ours.replacen(&from, &to, 1);
        assert_ne!(other, ours);
        assert_eq!(found(&pair, TRIGGERS, Some(&other)), differs, "{from}");
    }
    assert_eq!(found(&pair, TRIGGERS, None), Some((FORM, TRIGGERS)));
}

/// The converter reads the same table, and both sides give one answer.
#[test]
fn the_converter_makes_the_triggers_that_the_reader_expects() {
    for last_block in [false, true] {
        let pair = filled(last_block);
        let state = parts(&pair.source).unwrap();
        let world = world(&state).unwrap();
        let addresses = reconstruct::source_accounts(&world).unwrap().addresses;
        let made = triggers::convert(&world[TRIGGERS], &addresses).unwrap();
        assert_eq!(made, table_of(&pair.target, TRIGGERS));
    }
}

/// The list of the conversion decides whether a trigger may be missing. A trigger of the genesis
/// may not, and nothing of a missing one may stay.
#[test]
fn a_missing_trigger_is_in_the_list_and_leaves_nothing_behind() {
    let time = r#""Time""#;
    for (metadata, refusal) in [
        ("{}", None),
        (r#"{"__registered_block_height":2}"#, None),
        (r#"{"__registered_block_height":1}"#, Some((OPEN, TRIGGERS))),
    ] {
        let row = ("time_triggers", "any", Some(heavy(metadata)), None);
        let pair = beside(row, time);
        assert_eq!(refused(&pair), refusal, "{metadata}");
    }
    let pair = beside(("time_triggers", "any", Some(heavy("{}")), None), time);
    let row = |store, text: &str| (store, "any", Some(text.to_owned()), None);
    for left in [row("ids", time), row("contracts", r#"{"count":1}"#)] {
        let table = with_triggers(&no_trigger(), &[left], false);
        let refusal = found(&pair, TRIGGERS, Some(&table));
        assert_eq!(refusal, Some((OPEN, TRIGGERS)));
    }

    // Nobody dropped the good trigger by a fault: the list has one row more than that of the
    // converter.
    let mut lost = filled(false);
    lost.target = with(&lost.target, TRIGGERS, Some(&no_trigger()));
    let rows = run(&lost).unwrap();
    let list = everything_left(&lost.source);
    assert_eq!(rows.archived.len(), list.len() + 1);
}

/// Without this, the first one who registers the name of a trigger in the archive again would
/// get a trigger that others may run or change.
#[test]
fn a_permission_ends_with_the_trigger_that_it_names() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // Account 5 may run the trigger with this name, and has no other permission.
    let name = old(1);
    let row = ("time_triggers", name.as_str(), Some(heavy("{}")), None);
    let mut pair = beside(row, r#""Time""#);
    assert_eq!(refused(&pair), Some((AUTHORITY, PERMISSIONS)));

    let list = everything_left(&pair.source);
    let [row] = &list[..] else {
        panic!("one trigger stays behind")
    };
    assert_eq!(row.key, format!("time_triggers/{name}"));
    let ended = format!("ended_permissions=CanExecuteTrigger of {}", old(5));
    assert_eq!(row.detail, ended);

    let state = parts(&pair.source).unwrap();
    let addresses = reconstruct::source_accounts(&world(&state).unwrap())
        .unwrap()
        .addresses;
    for table in [PERMISSIONS, ROLES] {
        let raw = table_of(&pair.source, table);
        let gone = BTreeSet::from([name.clone()]);
        let (left, _) = owners::without_triggers(table, &raw, &gone).unwrap();
        let made = owners::convert(table, &left, &addresses).unwrap();
        pair.target = with(&pair.target, table, Some(&made));
    }
    assert!(!table_of(&pair.target, PERMISSIONS).contains("CanExecuteTrigger"));
    let rows = run(&pair).unwrap();
    assert!(rows.lines[2].starts_with("Compared permissions: 2 of 1 accounts. "));

    // The trigger goes on, so its permission may not be missing.
    pair.source = with(&pair.source, TRIGGERS, Some(&no_trigger()));
    assert_eq!(refused(&pair), Some((AUTHORITY, PERMISSIONS)));
}

/// The author of a contract gave another program. Every call of the old one must have its hash.
#[test]
fn a_call_has_the_program_that_its_address_has() {
    let text = "irohac1qyqqqqqqqqqqqqzdxunrxtm4v9a3nf9lfu7vy4w4y4rwlhcqard2w";
    let contract: ContractAddress = text.parse().unwrap();
    let [first, second] = ["one", "two"].map(Hash::new);
    let key = |hash| written(&ContractArtifactId::for_address(&contract, hash).unwrap());
    let one = |key: &str, row: &str| format!(r#"{{"revert":{{}},"blocks":{{"{key}":{row}}}}}"#);
    let called = |owner: String, called: Hash, recorded: Hash| {
        let call =
            executable::ContractInvocation::new(contract.clone(), called, "run".into(), None);
        let row = format!(
            r#"{{"executable":{{"ContractCall":{}}},"repeats":{{"Indefinitely":null}},"authority":"{owner}","filter":"PreCommit","retry_policy":null,"retry_state":null,"metadata":{{"contract_code_hash":"{}"}}}}"#,
            json::to_json(&call).unwrap(),
            hex::encode(recorded.as_ref()),
        );
        let kind = Some(r#""Time""#.to_owned());
        let rows = [
            ("time_triggers", "any", Some(row), None),
            ("ids", "any", kind, None),
        ];
        with_triggers(&no_trigger(), &rows, false)
    };
    let state = |state: &str, hash: Hash, triggers: &str| {
        let active = one(text, &json::to_json(&hash).unwrap());
        let state = with(state, "contract_instances", Some(&active));
        let state = with(&state, CODES, Some(&one(&key(hash), "[1]")));
        with(&state, TRIGGERS, Some(triggers))
    };
    let mut pair = pair();
    pair.source = state(&pair.source, first, &called(old(1), first, first));
    let manifest = one(&key(first), "{}");
    pair.source = with(&pair.source, MANIFESTS, Some(&manifest));
    let plain = pair.target.clone();

    pair.target = state(&plain, first, &called(new(1), first, first));
    let rows = run(&pair).unwrap();
    assert!(rows.lines[12].contains(" with a manifest: 1, and 0 of them "));
    pair.target = state(&plain, second, &called(new(1), second, second));
    let rows = run(&pair).unwrap();
    assert!(rows.lines[12].contains(" with a manifest: 1, and 1 of them "));

    // The call or the note has the program of the other State.
    for hashes in [[first, first], [first, second], [second, first]] {
        let [call, note] = hashes;
        pair.target = state(&plain, second, &called(new(1), call, note));
        assert_eq!(refused(&pair), Some((OPEN, TRIGGERS)));
    }
    // The program that the address names is not there.
    pair.target = state(&plain, second, &called(new(1), second, second));
    let refusal = found(&pair, CODES, Some(&one(&key(first), "[1]")));
    assert_eq!(refusal, Some((OPEN, CODES)));
}

#[test]
fn the_work_of_parliament_never_goes_on() {
    let pair = filled(true);
    for table in PARLIAMENT {
        let row = table_of(&pair.source, table);
        assert_ne!(row, EMPTY);
        assert_eq!(found(&pair, table, Some(&row)), Some((OPEN, table)));
        assert_eq!(found(&pair, table, None), Some((FORM, table)));
    }
    // A ballot or a credential of an attempt that is not there.
    let [attempts, ballots, credentials, _] = PARLIAMENT;
    let changed = |table: &str, from: &str, to: &str| {
        let mut pair = filled(false);
        swap(&mut pair.source, table, from, to);
        refused(&pair)
    };
    let [attempt, seat, other] = ["ff", "fd", "fb"].map(|byte| byte.repeat(32));
    assert_eq!(changed(ballots, &attempt, &other), Some((OPEN, ballots)));
    let refusal = changed(credentials, &seat, &other);
    assert_eq!(refusal, Some((OPEN, credentials)));

    // An attempt that took effect belongs to the agreement about the cut. The list does not name
    // it, and not its rows either.
    let mut decided = filled(false);
    let count = run(&decided).unwrap().archived.len();
    swap(&mut decided.source, attempts, "Active", "Enacted");
    assert_eq!(run(&decided).unwrap().archived.len(), count - 3);
}

#[test]
fn a_program_with_a_manifest_goes_on_with_the_same_bytes() {
    let mut pair = filled(true);
    let table = table_of(&pair.source, CODES);
    let rows = parts(&table).unwrap()["blocks"].to_string();
    let published = format!(r#"{{"revert":{{}},"blocks":{rows}}}"#);
    let present = parts(&rows).unwrap().keys().next().unwrap().to_string();
    let count = run(&pair).unwrap().archived.len();

    pair.source = with(&pair.source, MANIFESTS, Some(&published));
    assert_eq!(refused(&pair), Some((OPEN, CODES)));
    let goes = |row: &str| {
        let undo = format!(r#"{{"{present}":null}}"#);
        format!(r#"{{"revert":{undo},"blocks":{{"{present}":{row}}}}}"#)
    };
    assert_eq!(found(&pair, CODES, Some(&goes("[1,2]"))), None);
    let differs = Some((OPEN, CODES));
    assert_eq!(found(&pair, CODES, Some(&goes("[1,3]"))), differs);
    // Its undo row must be there too.
    let lost = goes("[1,2]").replace(&format!(r#"{{"{present}":null}}"#), "{}");
    assert_eq!(found(&pair, CODES, Some(&lost)), differs);
    assert_eq!(found(&pair, CODES, None), Some((FORM, CODES)));

    pair.target = with(&pair.target, CODES, Some(&goes("[1,2]")));
    let rows = run(&pair).unwrap();
    assert_eq!(rows.archived.len(), count - 1);
    assert!(rows.lines[12].contains("Programs with a manifest: 1, "));
}
