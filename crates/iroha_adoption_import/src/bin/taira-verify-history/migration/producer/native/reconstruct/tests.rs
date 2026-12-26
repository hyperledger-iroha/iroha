//! Cold migration schema and owner binding checks. No network or keys.
use super::*;

#[test]
fn isolated_readback_cannot_clear_execution_refusals() {
    let mut report = Refusals::default();
    let mut fields = Status::new();
    for (key, code) in [
        ("world.contract_manifests", 1198),
        ("world.runtime_change_sets", 1239),
        ("world.contract_code", 1198),
    ] {
        assert_eq!(require_blockers(&report), Err(1280));
        report.reject(&mut fields, key.to_owned(), code);
    }
    assert!(require_blockers(&report).is_ok());
    report.fields.get_mut("world.runtime_change_sets").unwrap()[0] = 1202;
    assert_eq!(require_blockers(&report), Err(1280));
}

#[test]
fn split_read_requires_a_keyed_projection_and_only_the_four_custody_refusals() {
    let mut report = Refusals::default();
    let mut fields = Status::new();
    let expected = [
        ("world.runtime_change_sets", 1239),
        ("world.contract_manifests", 1198),
        ("world.contract_code", 1198),
        ("world.smart_contract_state", 1287),
    ];
    for (field, code) in expected {
        assert!(!report.split_read_matches(true));
        report.reject(&mut fields, field.to_owned(), code);
    }
    assert!(!report.split_read_matches(false));
    assert!(report.split_read_matches(true));
    for (field, code) in expected {
        report.fields.get_mut(field).unwrap()[0] = code + 1;
        assert!(!report.split_read_matches(true), "{field}");
        report.fields.get_mut(field).unwrap()[0] = code;
    }
    report.reject(&mut fields, "state.world".to_owned(), 290);
    assert!(!report.split_read_matches(true));
    report.fields.remove("state.world");
    assert!(report.split_read_matches(true));
    // The bridge transfers convert and verify. Neither a failed sender check
    // nor a Core SCCP refusal is part of the expected custody result.
    for code in [654, 204] {
        report.reject(&mut fields, "state.sccp".to_owned(), code);
        assert!(!report.split_read_matches(true), "{code}");
        assert_eq!(fields["state.sccp"], "rejected");
        report.fields.remove("state.sccp");
        assert!(report.split_read_matches(true));
    }
    // A second refusal on an expected field is a failed read.
    report.reject(&mut fields, "world.contract_code".to_owned(), 1199);
    assert_eq!(report.fields["world.contract_code"], [1198, 1199]);
    assert!(!report.split_read_matches(true));
}

#[test]
fn projected_runtime_never_replaces_previous_storage_or_reuses_a_changed_selection() {
    let definitions = r#"{"revert":{},"blocks":{}}"#;
    for (cell, table, code) in [
        (r#"{"revert":{"value":{}},"blocks":{}}"#, definitions, 1242),
        (
            r#"{"revert":null,"blocks":{}}"#,
            r#"{"revert":{"old":null},"blocks":{}}"#,
            1242,
        ),
        (r#"{"revert":null,"blocks":{}}"#, definitions, 1251),
    ] {
        let mut world = Parts::from([
            ("runtime_selection", Cow::Borrowed(cell)),
            ("runtime_definitions", Cow::Borrowed(table)),
        ]);
        let before = world.clone();
        let mut status = Status::new();
        assert_eq!(review_runtime(&mut world, &mut status, 22_451), Err(code));
        assert_eq!(world, before);
        assert!(status.is_empty());
        world.insert(
            "parliament_anonymous_runtime_enactments",
            Cow::Borrowed(definitions),
        );
        assert_eq!(review_runtime(&mut world, &mut status, 22_451), Err(1242));
    }
}

#[test]
fn private_registry_preserves_undo_and_refuses_unbound_owners() {
    let raw = r#"{"revert":{"value":{"records":[]}},"blocks":{"records":[]}}"#;
    let mapping = BTreeMap::new();
    assert_eq!(dataspaces(raw, &mapping).unwrap(), raw);
    assert!(dataspaces(&raw.replace("\"value\"", "\"prior\""), &mapping).is_err());
    assert!(dataspaces(&raw.replace("[]", "[{\"owner\":\"retired\"}]"), &mapping).is_err());
    assert!(dataspaces(&raw.replace("[]", "[],\"unsigned\":true"), &mapping).is_err());
}

#[test]
fn election_import_never_invents_a_signature_or_replaces_a_decision() {
    let old = r#"{"revert":{},"blocks":{"2":{"preparation":{},"outcome":null,"credentials":null,"readiness":[]}}}"#;
    let native = old.replace("\"readiness\":[]", "\"readiness\":[],\"pq_readiness\":[]");
    check_transitions(old, &native).unwrap();
    for change in [
        native.replace("\"pq_readiness\":[]", "\"pq_readiness\":[1]"),
        native.replace("\"outcome\":null", "\"outcome\":true"),
        native.replace("\"2\"", "\"3\""),
        native.replace("\"revert\":{}", "\"revert\":{\"2\":null}"),
    ] {
        assert!(check_transitions(old, &change).is_err());
    }
    assert!(check_transitions(&native, &native).is_err());
    let undo = old.replace("\"revert\":{}", "\"revert\":{\"2\":null}");
    assert!(check_transitions(&undo, &native).is_err());
}

#[test]
fn refusal_preserves_multiple_causes_without_echoing_data() {
    let mut failures = Refusals::default();
    let mut status = Status::new();
    for code in [89, 231, 231] {
        failures.reject(&mut status, "world.accounts".into(), code);
    }
    assert_eq!(failures.first, Some(89));
    assert_eq!(failures.fields["world.accounts"], [89, 231]);
    assert_eq!(status["world.accounts"], "rejected");
    assert_eq!(status.len(), 1);
}

#[test]
fn custody_keys_follow_the_native_storage_codec() {
    use iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1 as Key;
    let rows = Wallet::from([(
        Key::from_parts(4, [0xab; 32], [7; 32], [0; 32]),
        vec![3, 200],
    )]);
    let field = encode_wallet(&rows).unwrap();
    assert_eq!(decode_wallet(&field).unwrap(), rows);
    assert!(decode_wallet(&field.to_lowercase()).is_err());
    assert!(decode_wallet(&field.replace("AB", "X")).is_err());
    assert!(decode_wallet(&field.replace("\"revert\":{}", "\"revert\":{\"x\":null}")).is_err());
}

#[test]
fn raw_index_preserves_application_bytes_and_refuses_ambiguous_sources() {
    let raw = r#"{"a":{"z":123,"p":[null,"\"quoted\""]},"b":[]}"#;
    let rows = parts(raw).unwrap();
    assert_eq!(join(&rows, &["a", "b"]).unwrap(), raw);
    assert!(join(&rows, &["a"]).is_err());
    assert!(join(&rows, &["a", "a", "b"]).is_err());
    for malformed in [
        r#"{"a":1,"a":2}"#,
        r#"{"\u0061":1}"#,
        r#"{"a":1}tail"#,
        "[]",
        "{",
    ] {
        assert!(parts(malformed).is_err());
    }
    let mut status = Status::new();
    assert!(checked_source(raw, "world", &["a"], &mut status).is_err());
    checked_source(raw, "world", &["a", "b"], &mut status).unwrap();
    assert_eq!(status.len(), 2);
}

#[test]
fn direct_owners_preserve_undo_and_leave_signed_values_alone() {
    let map = BTreeMap::from([
        ("old".into(), "new".into()),
        ("prior".into(), "other".into()),
    ]);
    let raw = r#"{"revert":{"prior":null},"blocks":{"old":{"z":"old","a":3}}}"#;
    assert_eq!(
        owner_keys(raw, &map).unwrap(),
        r#"{"revert":{"other":null},"blocks":{"new":{"z":"old","a":3}}}"#
    );
    assert!(owner_keys(raw, &BTreeMap::new()).is_err());
    let mut conflict = map;
    conflict.insert("prior".into(), "new".into());
    assert!(owner_keys(r#"{"revert":{},"blocks":{"old":1,"prior":2}}"#, &conflict).is_err());
    assert!(owner_keys(r#"{"revert":{},"blocks":{},"ignored":{}}"#, &conflict).is_err());
}

#[test]
fn projected_owners_must_survive_the_complete_import() {
    let current = value(r#"{"blocks":{"a":"1","b":"2"}}"#).unwrap();
    let projection = value(r#"{"blocks":{"b":"2"}}"#).unwrap();
    subset(&current, &projection).unwrap();
    assert!(subset(&projection, &current).is_err());
    assert!(subset(&current, &value(r#"{"blocks":{"a":"2"}}"#).unwrap()).is_err());
    assert!(blocks(&Value::Bool(false)).is_err());
    assert_eq!(value(&encode(&current).unwrap()).unwrap(), current);
}

#[test]
fn whole_state_requires_all_authenticated_inputs_and_never_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let out = tmp.path().canonicalize().unwrap().join("review");
    publish(&out, 1, b"{}", None).unwrap();
    assert!(publish(&out, 1, b"changed", None).is_err());
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    let requests = tmp.path().canonicalize().unwrap().join("requests");
    publish(&requests, 1, b"{}", Some("request")).unwrap();
    assert_eq!(
        std::fs::read(requests.join("manifest-requests.json")).unwrap(),
        b"request"
    );
    assert_eq!(std::fs::read(out.join("state-review.json")).unwrap(), b"{}");
    assert!(super::super::run(&[], true).is_err());
}

#[test]
fn retained_decisions_and_both_definition_images_are_bound_to_the_source() {
    let plan = Projection {
        root: "2".to_owned(),
        definitions: r#"{"inactive":4,"new":6}"#.to_owned(),
        additions: BTreeSet::from(["new".to_owned()]),
    };
    let original = r#"{"revert":{},"blocks":{"closed":1}}"#;
    let root = r#"{"revert":{"value":1},"blocks":2}"#;
    let defs = r#"{"revert":{"new":null},"blocks":{"new":6,"inactive":4}}"#;
    let check = |history: &str, selection: &str, publications: &str| {
        let target = Parts::from([
            ("runtime_change_sets", Cow::Borrowed(history)),
            ("runtime_selection", Cow::Borrowed(selection)),
            ("runtime_definitions", Cow::Borrowed(publications)),
        ]);
        check_runtime_images(&target, original, "1", &plan)
    };
    assert_eq!(check(original, root, defs), Ok(()));
    for changed in [
        original.replace("closed", "substitute"),
        original.replace("{}", r#"{"closed":null}"#),
        original.replace("{}", r#"{"sixth":{"value":"Scheduled"}}"#),
        original.replace("1}", r#"1,"sixth":2}"#),
    ] {
        assert_eq!(check(&changed, root, defs), Err(1281));
    }
    assert_eq!(check(original, &root.replace('2', "3"), defs), Err(1282));
    assert_eq!(check(original, &root.replace('1', "3"), defs), Err(1283));
    assert_eq!(check(original, root, &defs.replace('4', "3")), Err(1284));
    for changed in [
        defs.replace("null", r#"{"value":6}"#),
        defs.replace(r#""new":null"#, ""),
        defs.replace("null", r#"null,"inactive":null"#),
        defs.replacen("new", "inactive", 1),
    ] {
        assert_eq!(check(original, root, &changed), Err(1285));
    }
}

#[test]
fn complete_publication_map_is_bounded_separately_from_world_fields() {
    let pairs = (0..1248)
        .map(|i| format!(r#""{i:064X}":{i}"#))
        .collect::<Vec<_>>()
        .join(",");
    let raw = format!("{{{pairs}}}");
    assert_eq!(parts(&raw), Err(2));
    assert_eq!(bounded_parts(&raw, 2048).unwrap().len(), 1248);
    assert_eq!(bounded_parts(&raw, 1247), Err(2));
    assert_eq!(
        bounded_parts(&format!(r#"{{{pairs},{pairs}}}"#), 4096),
        Err(6)
    );
}
