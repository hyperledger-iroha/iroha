//! Synthetic triggers. No signing keys or chain payloads are captured.
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_core::smartcontracts::isi::triggers::set::SetReadOnly as _;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountController,
    events::{data::DataEventFilter, execute_trigger::ExecuteTriggerEventFilter},
};

/// The text of one canonical frame, as the State holds a filter or an instruction.
pub(super) fn framed<T: norito::NoritoSerialize>(value: &T) -> String {
    let mut text = String::new();
    json::write_canonical_base64_json(value, &mut text);
    text
}

/// One account of the old network: its old controller, its old address and its new ID.
/// `addresses` learns it.
pub(super) fn known(
    seed: u8,
    addresses: &mut BTreeMap<String, String>,
) -> (AccountController, String, AccountId) {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let old = AccountController::single(key.public_key().clone());
    let address =
        retired_literal(&predecessor_id_bytes(&old).unwrap(), TAIRA_DISCRIMINANT).unwrap();
    let new = AccountId::new(key.public_key().clone());
    addresses.insert(address.clone(), new.to_string());
    (old, address, new)
}

/// The refusal of one trigger of the owner `original`.
pub(super) fn refused(code: u32, store: &str, id: &str) -> Refusal {
    Refusal {
        code,
        trigger: Some(format!("trigger={id} store={store} owner=original")),
    }
}

/// The trigger `key` of the owner `original`, in the list of everything that stays behind.
pub(super) fn kept(code: u32, key: &str, undo: bool, action: &str) -> Archived {
    Archived {
        table: "triggers",
        key: key.to_owned(),
        owner: "original".to_owned(),
        why: reason(code).unwrap(),
        signed: false,
        undo,
        sha256: Archived::digest(action),
        kept: false,
        detail: String::new(),
    }
}

/// The action of the two triggers in [`fixture`].
pub(super) const ACTION: &str = r#"{"executable":{"Instructions":[]},"repeats":{"Indefinitely":null},"authority":"original","filter":"PreCommit","retry_policy":null,"retry_state":null,"metadata":{"text":"original"}}"#;

/// The same triggers, but the block at `height` registered them.
pub(super) fn registered(raw: &str, height: &str) -> String {
    let found = r#""metadata":{"#;
    raw.replace(
        found,
        &format!(r#"{found}"__registered_block_height":{height},"#),
    )
}

/// A time trigger with an empty list of instructions, once as a current row and once as the undo
/// row of another trigger.
pub(super) fn fixture() -> (BTreeMap<String, String>, String) {
    let key = KeyPair::from_seed(vec![4; 32], Algorithm::Ed25519);
    let id = AccountId::new(key.public_key().clone());
    let ids = BTreeMap::from([("original".to_owned(), id.to_string())]);
    let raw = format!(
        concat!(
            r#"{{"data_triggers":{{"revert":{{}},"blocks":{{}}}},"pipeline_triggers":{{"revert":{{}},"blocks":{{}}}},"#,
            r#""time_triggers":{{"revert":{{"prior":{{"value":{0}}},"tick":null}},"blocks":{{"tick":{0}}}}},"#,
            r#""by_call_triggers":{{"revert":{{}},"blocks":{{}}}},"ids":{{"revert":{{"prior":{{"value":"Time"}},"tick":null}},"blocks":{{"tick":"Time"}}}},"#,
            r#""contracts":{{"revert":{{}},"blocks":{{}}}}}}"#
        ),
        ACTION
    );
    (ids, raw)
}

#[test]
fn empty_set_and_original_undo_are_preserved() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let empty = json::to_json(&Set::default()).unwrap();
    assert_eq!(convert(&empty, &BTreeMap::new()).unwrap(), empty);
    let (ids, raw) = fixture();
    let expected = raw.replace(
        r#""authority":"original""#,
        &format!(r#""authority":"{}""#, ids["original"]),
    );
    let new = convert(&raw, &ids).unwrap();
    assert_eq!(new, expected);
    assert_eq!(new.matches(r#""text":"original""#).count(), 2);
    let decoded: Set = json::from_str(&new).unwrap();
    assert_eq!(json::to_json(&decoded).unwrap(), new);
}

/// The new table, which Core opens as a whole, and the rows that stay behind.
fn opened(raw: &str, ids: &BTreeMap<String, String>) -> (String, Vec<Archived>) {
    let (table, left) = converted(raw, ids).unwrap();
    assert_eq!(convert(raw, ids).unwrap(), table);
    let set: Set = json::from_str(&table).unwrap();
    // Each action has its entry in `ids` and the other way round, and every program its caller.
    assert_eq!(set.view().validate_world_contract_rows(), Ok(()));
    (table, left)
}

/// Any account can register such a trigger. Before 26 December 2026 each of these refused every
/// later cut, also as the undo row of a trigger that is gone.
#[test]
fn a_trigger_that_cannot_be_converted_stays_in_the_archive_in_both_images() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, raw) = fixture();
    let empty = json::to_json(&Set::default()).unwrap();
    for (code, addresses, from, to) in [
        // An owner that is no account, and forms that this module or Core does not read.
        (860, &BTreeMap::new(), "PreCommit", "PreCommit"),
        (864, &ids, "PreCommit", "Unknown"),
        (875, &ids, "Indefinitely", "Sometimes"),
        (877, &ids, r#""authority":"#, r#""authority": "#),
        (887, &ids, "Instructions", "Unknown"),
    ] {
        let action = ACTION.replace(from, to);
        assert!(reason(code).unwrap().contains(&code.to_string()) || code == 864);
        assert_eq!(
            opened(&raw.replace(ACTION, &action), addresses),
            (
                empty.clone(),
                vec![
                    kept(code, "time_triggers/tick", false, &action),
                    kept(code, "time_triggers/prior", true, &action),
                ]
            ),
            "{to}"
        );
        // Only the trigger that the last block removed has this form. The other one goes on.
        let one = raw.replacen(ACTION, &action, 1);
        if code != 860 {
            let gone = format!(r#""prior":{{"value":{action}}},"#);
            let rest = one
                .replace(&gone, "")
                .replace(r#""prior":{"value":"Time"},"#, "");
            assert!(!rest.contains("prior"));
            assert_eq!(
                opened(&one, addresses),
                (
                    rest.replace("\"original\",\"f", &format!("\"{}\",\"f", ids["original"])),
                    vec![kept(code, "time_triggers/prior", true, &action)]
                ),
                "{to}"
            );
        }
    }
}

/// Nobody can write the height of the registration, so nobody can pass as genesis. The name of
/// a trigger says nothing.
#[test]
fn only_a_trigger_of_genesis_still_refuses_and_no_name_makes_one() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (_, raw) = fixture();
    let none = BTreeMap::new();
    for name in ["tick", "sora", "root", "validation_fee_payout"] {
        let raw = raw.replace("tick", name);
        assert_eq!(
            convert(&registered(&raw, "1"), &none),
            Err(refused(860, "time_triggers", name))
        );
        for height in ["2", "22508", r#""1""#, "null", "[1]"] {
            let (table, left) = opened(&registered(&raw, height), &none);
            assert_eq!(table, json::to_json(&Set::default()).unwrap());
            assert_eq!(left[0].key, format!("time_triggers/{name}"));
            assert_eq!(left.len(), 2);
        }
    }
    // One that can be converted goes on, whoever made it.
    let (ids, raw) = fixture();
    let raw = registered(&raw, "1");
    let (table, left) = opened(&raw, &ids);
    assert_eq!(table.len(), raw.len() + 2 * (ids["original"].len() - 8));
    assert!(left.is_empty());
}

#[test]
fn a_damaged_table_refuses_as_before() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, raw) = fixture();
    let twice = raw.replacen("\"metadata\":", "\"metadata\":{},\"metadata\":", 1);
    assert_eq!(
        convert(&twice, &ids).unwrap_err(),
        Refusal {
            code: 853,
            trigger: Some("trigger=prior store=time_triggers owner=unknown".to_owned()),
        }
    );
    let less = raw.replacen(r#""retry_state":null,"#, "", 1);
    assert_eq!(
        convert(&less, &ids),
        Err(refused(857, "time_triggers", "prior"))
    );
    for (code, from, to) in [
        (856, "\"value\":", "\"other\":"),
        (871, "{\"value\":", "{\"other\":0,\"value\":"),
        (877, r#","tick":"#, r#", "tick":"#),
        (877, r#""contracts":"#, r#" "contracts":"#),
        (869, r#""contracts":"#, r#""programs":"#),
    ] {
        let bad = raw.replacen(from, to, 1);
        assert_ne!(bad, raw);
        assert_eq!(convert(&bad, &ids), Err(Refusal::from(code)), "{to}");
    }
}

/// One store: its undo rows and its rows, each as `"key":value`.
fn stored(name: &str, undo: &str, now: &str) -> String {
    format!(r#""{name}":{{"revert":{{{undo}}},"blocks":{{{now}}}}}"#)
}

/// A table with time triggers, triggers by call, their kinds and their programs.
fn source(time: [&str; 2], call: [&str; 2], kinds: [&str; 2], programs: &str) -> String {
    let none = |name| stored(name, "", "");
    [
        format!("{{{}", none("data_triggers")),
        none("pipeline_triggers"),
        stored("time_triggers", time[0], time[1]),
        stored("by_call_triggers", call[0], call[1]),
        stored("ids", kinds[0], kinds[1]),
        format!("{}}}", stored("contracts", "", programs)),
    ]
    .join(",")
}

/// The last block can change a trigger, or put another one under its ID.
#[test]
fn an_undo_row_follows_the_trigger_of_the_present_image() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, _) = fixture();
    let good = ACTION;
    let bad = ACTION.replace("Instructions", "Unknown");
    let bad = bad.as_str();
    let filter = json::to_json(&ExecuteTriggerEventFilter::new()).unwrap();
    let by_call = ACTION.replace("\"PreCommit\"", &filter);
    let row = |id: &str, action: &str| format!(r#""{id}":{action}"#);
    let before = |id: &str, action: &str| format!(r#""{id}":{{"value":{action}}}"#);
    let new = |table: String| {
        table.replace(
            r#""authority":"original""#,
            &format!(r#""authority":"{}""#, ids["original"]),
        )
    };
    let beside = row("beside", good);
    let and = |rest: &str| format!("{beside},{rest}");
    let kind = r#""beside":"Time""#;
    let kinds = format!(r#"{kind},"tick":"Time""#);
    let kinds = kinds.as_str();
    let null = r#""tick":null"#;
    let none = ["", ""];

    // The last block repaired it. `ids` has no undo row, because the kind is the same.
    let change = before("tick", bad);
    assert_eq!(
        opened(
            &source([&change, &and(&row("tick", good))], none, ["", kinds], ""),
            &ids
        ),
        (
            new(source(
                [null, &and(&row("tick", good))],
                none,
                [null, kinds],
                ""
            )),
            vec![kept(887, "time_triggers/tick", true, bad)]
        )
    );
    // The last block spoiled it, or made it. The list names the present row and no undo row.
    let was = before("tick", good);
    for undo in [was.as_str(), null] {
        assert_eq!(
            opened(
                &source([undo, &and(&row("tick", bad))], none, ["", kinds], ""),
                &ids
            ),
            (
                new(source(["", &beside], none, ["", kind], "")),
                vec![kept(887, "time_triggers/tick", false, bad)]
            )
        );
    }
    // The last block removed a trigger by call and gave its ID to this one.
    let called = before("tick", &by_call);
    let former = r#""tick":{"value":"ExecuteTrigger"}"#;
    assert_eq!(
        opened(
            &source(
                [null, &and(&row("tick", bad))],
                [&called, ""],
                [former, kinds],
                ""
            ),
            &ids
        ),
        (
            new(source(["", &beside], [&called, ""], [former, kind], "")),
            vec![kept(887, "time_triggers/tick", false, bad)]
        )
    );
}

/// The program lies in a store of its own. It goes with the trigger that brought it.
#[test]
fn a_program_stays_behind_with_its_trigger() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, _) = fixture();
    let hash = iroha_crypto::Hash::new(b"a program");
    let work = format!(r#"{{"Ivm":{}}}"#, json::to_json(&hash).unwrap());
    let action = ACTION.replace(r#"{"Instructions":[]}"#, &work);
    let program = format!(r#"{}:{{"count":1}}"#, json::to_json(&hash).unwrap());
    let raw = source(
        [r#""tick":null"#, &format!(r#""tick":{action}"#)],
        ["", ""],
        [r#""tick":null"#, r#""tick":"Time""#],
        &program,
    );
    assert_eq!(
        opened(&raw, &ids),
        (
            json::to_json(&Set::default()).unwrap(),
            vec![kept(884, "time_triggers/tick", false, &action)]
        )
    );
    // The list of the calls to a contract must not stop at it, also in the old table.
    assert!(calls(&raw).unwrap().is_empty());
}

/// Every reason names its codes, and no code of a damaged table has one.
#[test]
fn a_fault_of_the_table_is_never_a_reason_to_leave_a_trigger_behind() {
    let left: Vec<u32> = (0..2_000).filter(|code| reason(*code).is_some()).collect();
    assert_eq!(
        left,
        [
            860, 862, 863, 864, 865, 875, 876, 877, 878, 880, 881, 882, 883, 884, 885, 886, 887,
            900, 901, 903, 904, 905, 908
        ]
    );
}

#[test]
fn data_and_by_call_actions_keep_exact_filter_and_instruction_frames() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, _) = fixture();
    let data = json::to_json(&DataEventFilter::Any).unwrap();
    let call = json::to_json(&ExecuteTriggerEventFilter::new()).unwrap();
    let action = |filter: &str, metadata: &str| {
        format!(
            r#"{{"executable":{{"Instructions":[]}},"repeats":{{"Indefinitely":null}},"authority":"original","filter":{filter},"retry_policy":null,"retry_state":null,"metadata":{metadata}}}"#
        )
    };
    let scope = r#"{"__data_scope_authorization_v1":0}"#;
    let raw = format!(
        concat!(
            r#"{{"data_triggers":{{"revert":{{}},"blocks":{{"one":{0},"two":{0}}}}},"#,
            r#""pipeline_triggers":{{"revert":{{}},"blocks":{{}}}},"time_triggers":{{"revert":{{}},"blocks":{{}}}},"#,
            r#""by_call_triggers":{{"revert":{{}},"blocks":{{"three":{1}}}}},"#,
            r#""ids":{{"revert":{{}},"blocks":{{"one":"Data","three":"ExecuteTrigger","two":"Data"}}}},"#,
            r#""contracts":{{"revert":{{}},"blocks":{{}}}}}}"#
        ),
        action(&data, scope),
        action(&call, "{}")
    );
    let out = convert(&raw, &ids).unwrap();
    assert_eq!(
        out,
        raw.replace("\"original\"", &format!("\"{}\"", ids["original"]))
    );
    // One selector in another form keeps only its own trigger back.
    for (code, filter, metadata, key, kind) in [
        (862, &data, scope, "data_triggers/one", r#""one":"Data","#),
        (
            865,
            &call,
            "{}",
            "by_call_triggers/three",
            r#""three":"ExecuteTrigger","#,
        ),
    ] {
        let bad = action("\"invalid\"", metadata);
        let id = key.split_once('/').unwrap().1;
        let source = raw.replacen(
            &format!(r#""{id}":{}"#, action(filter, metadata)),
            &format!(r#""{id}":{bad}"#),
            1,
        );
        let moved = source.replace("\"original\"", &format!("\"{}\"", ids["original"]));
        let row = format!(r#""{id}":{bad}"#).replace("original", &ids["original"]);
        let rest = moved
            .replace(&format!("{row},"), "")
            .replace(&row, "")
            .replace(kind, "");
        assert_eq!(
            opened(&source, &ids),
            (rest, vec![kept(code, key, false, &bad)])
        );
    }
}

/// A table that is refused as a whole belongs to no trigger.
#[test]
fn a_refusal_prints_its_code_its_trigger_and_the_owner_in_one_line() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (_, raw) = fixture();
    let whole = convert("{}", &BTreeMap::new()).unwrap_err();
    assert_eq!(whole, Refusal::from(869));
    assert_eq!(whole.to_string(), "869");
    // The names come from the old State. A line break in one must not start a new line.
    let odd = registered(&raw, "1")
        .replace(r#""tick""#, r#""ti\nck""#)
        .replace(r#""original","filter""#, r#""ori\nginal","filter""#);
    assert_eq!(
        convert(&odd, &BTreeMap::new()).unwrap_err().to_string(),
        r"860 trigger=ti\nck store=time_triggers owner=ori\nginal"
    );
}
