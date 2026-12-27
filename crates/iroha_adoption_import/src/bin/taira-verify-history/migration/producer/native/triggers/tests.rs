//! Synthetic triggers. No signing keys or chain payloads are captured.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::events::{data::DataEventFilter, execute_trigger::ExecuteTriggerEventFilter};

fn fixture() -> (BTreeMap<String, String>, String) {
    let key = KeyPair::from_seed(vec![4; 32], Algorithm::Ed25519);
    let id = AccountId::new(key.public_key().clone());
    let ids = BTreeMap::from([("original".to_owned(), id.to_string())]);
    let action = r#"{"executable":{"Instructions":[]},"repeats":{"Indefinitely":null},"authority":"original","filter":"PreCommit","retry_policy":null,"retry_state":null,"metadata":{"text":"original"}}"#;
    let raw = format!(
        concat!(
            r#"{{"data_triggers":{{"revert":{{}},"blocks":{{}}}},"pipeline_triggers":{{"revert":{{}},"blocks":{{}}}},"#,
            r#""time_triggers":{{"revert":{{"prior":{{"value":{0}}},"tick":null}},"blocks":{{"tick":{0}}}}},"#,
            r#""by_call_triggers":{{"revert":{{}},"blocks":{{}}}},"ids":{{"revert":{{"prior":{{"value":"Time"}},"tick":null}},"blocks":{{"tick":"Time"}}}},"#,
            r#""contracts":{{"revert":{{}},"blocks":{{}}}}}}"#
        ),
        action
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

#[test]
fn refuses_unknown_authority_changed_metadata_and_noncanonical_bodies() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (ids, raw) = fixture();
    assert_eq!(convert(&raw, &BTreeMap::new()), Err(860));
    assert_eq!(
        convert(&raw.replacen("PreCommit", "Unknown", 1), &ids),
        Err(864)
    );
    assert!(convert(&raw.replacen("Instructions", "Unknown", 1), &ids).is_err());
    assert!(
        convert(
            &raw.replacen("\"metadata\":", "\"metadata\":{},\"metadata\":", 1),
            &ids
        )
        .is_err()
    );
    assert!(convert(&raw.replacen("\"authority\":", "\"authority\": ", 1), &ids).is_err());
    assert!(convert(&raw.replacen("\"value\":", "\"other\":", 1), &ids).is_err());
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
    let raw = format!(
        concat!(
            r#"{{"data_triggers":{{"revert":{{}},"blocks":{{"one":{0},"two":{0}}}}},"#,
            r#""pipeline_triggers":{{"revert":{{}},"blocks":{{}}}},"time_triggers":{{"revert":{{}},"blocks":{{}}}},"#,
            r#""by_call_triggers":{{"revert":{{}},"blocks":{{"three":{1}}}}},"#,
            r#""ids":{{"revert":{{}},"blocks":{{"one":"Data","three":"ExecuteTrigger","two":"Data"}}}},"#,
            r#""contracts":{{"revert":{{}},"blocks":{{}}}}}}"#
        ),
        action(&data, r#"{"__data_scope_authorization_v1":0}"#),
        action(&call, "{}")
    );
    let out = convert(&raw, &ids).unwrap();
    assert_eq!(
        out,
        raw.replace("\"original\"", &format!("\"{}\"", ids["original"]))
    );
    assert_eq!(
        convert(&raw.replacen(&call, "\"invalid\"", 1), &ids),
        Err(865)
    );
    assert_eq!(
        convert(&raw.replacen(&data, "\"invalid\"", 1), &ids),
        Err(862)
    );
}
