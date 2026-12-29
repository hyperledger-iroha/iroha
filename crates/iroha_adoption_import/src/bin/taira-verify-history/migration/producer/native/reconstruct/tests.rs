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

/// Anybody could register an account with a policy that this release cannot hold. The refusal
/// must name it, and no other account.
#[test]
fn an_account_with_a_policy_above_the_limit_is_named() {
    use iroha_adoption_import::predecessor::{
        PREDECESSOR_MAX_DECODED_I105_SYMBOLS, PREDECESSOR_MULTISIG_HEADER, predecessor_i105,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::curve::CurveId;
    // Fifty ML-DSA-87 members have 260,066 encoded bytes, and each one takes 5,201.
    let policy = |count: u8| {
        let algorithm = Algorithm::MlDsa87;
        let mut keys: Vec<_> = (1..=count)
            .map(|seed| {
                let pair = KeyPair::from_seed(vec![seed; 32], algorithm);
                pair.public_key().to_bytes().1.to_vec()
            })
            .collect();
        keys.sort_unstable();
        let mut id = vec![PREDECESSOR_MULTISIG_HEADER, 1, 1, 0, 1, 0, count];
        for key in keys {
            id.extend([CurveId::from_algorithm(algorithm).as_u8(), 0, 1]);
            id.extend(u16::try_from(key.len()).unwrap().to_be_bytes());
            id.extend(key);
        }
        predecessor_i105(&id, super::super::TAIRA_DISCRIMINANT)
    };
    let (fits, large) = (policy(50), policy(51));
    let long = format!(
        "test{}",
        "0".repeat(PREDECESSOR_MAX_DECODED_I105_SYMBOLS + 1)
    );
    let world = |now: &str, before: &str| {
        let table = format!(r#"{{"revert":{{{before}}},"blocks":{{{now}}}}}"#);
        Parts::from([("accounts", Cow::Owned(table))])
    };
    assert_eq!(too_large(&world(&format!(r#""{fits}":{{}}"#), "")), [""; 0]);
    let both = format!(r#""{fits}":{{}},"{large}":{{}},"{long}":{{}}"#);
    let lines = too_large(&world(&both, &format!(r#""{large}":null"#)));
    let [first, second] = &lines[..] else {
        panic!("{lines:?}");
    };
    let digest = hex::encode(hash(long.as_bytes()));
    assert!(first.starts_with("the account test0000") && first.contains(&digest));
    assert!(first.ends_with("account address decode resource limit exceeded"));
    let digest = hex::encode(hash(large.as_bytes()));
    assert!(second.contains(&digest), "{second}");
    assert!(second.ends_with("encodes to 265267 bytes, over the 262144-byte bound"));
}

/// A review mode may report a refused field. A State for the cut may not have one.
#[test]
fn a_state_for_the_cut_has_no_refused_field() {
    let mut status = Status::from([("state.world".to_owned(), "verified")]);
    let mut diagnostic = Refusals::default();
    assert_eq!(require_complete(&status, &diagnostic), Ok(()));
    let without_world = Status::new();
    let text = require_complete(&without_world, &diagnostic).unwrap_err();
    assert!(text.contains("1754"), "{text}");
    diagnostic.reject(&mut status, "world.contract_code".into(), 1198);
    let text = require_complete(&status, &diagnostic).unwrap_err();
    assert!(text.contains("1198"), "{text}");
    assert!(text.contains("world.contract_code"), "{text}");
    assert!(text.ends_with(" rows: none"), "{text}");
    // The operators read here what must end on the original network.
    diagnostic.rows = ["1780 in game_sessions", "1782 in vpn_leases"]
        .map(str::to_owned)
        .into();
    let text = require_complete(&status, &diagnostic).unwrap_err();
    let rows = " rows: 1780 in game_sessions; 1782 in vpn_leases";
    assert!(text.ends_with(rows), "{text}");
    // A field without a number is refused too.
    let text = require_complete(&status, &Refusals::default()).unwrap_err();
    assert!(text.contains("1754"), "{text}");
}

/// The multisig rule compares deadlines with the creation time of block A, in milliseconds.
#[test]
fn the_time_of_the_cut_is_the_creation_time_of_the_newest_source_block() {
    let time = |raw: &str| source_time(&parts(raw).unwrap());
    let tip = |previous: &str, newest: &str| {
        format!(
            r#"{{"native_execution_tip":{{"revert":{{"value":{previous}}},"blocks":{newest}}}}}"#
        )
    };
    let [previous, newest] = [16, 17].map(|time| format!(r#"{{"creation_time_ms":{time}}}"#));
    assert_eq!(time(&tip(&previous, &newest)), Ok(17));
    assert_eq!(time(&tip(&previous, "{}")), Err(1290));
    assert_eq!(time("{}"), Err(1290));
}

/// Only the mode for the cut installs signed objects, and it never runs without them.
#[test]
fn signed_objects_and_the_mode_for_the_cut_belong_together() {
    use iroha_data_model::asset::AssetDefinitionId;
    let mut uuid = [7; 16];
    uuid[6] = 0x47;
    uuid[8] = 0x87;
    let outcomes = Outcomes::new();
    let at = At {
        height: 9,
        block: [1; 32],
        source_snapshot: [2; 32],
    };
    let escrow = super::super::AssetId::new(
        AssetDefinitionId::from_uuid_bytes(uuid).unwrap(),
        AccountId::protocol(
            iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY,
            &[b"test"],
        ),
    );
    let signed = Installed {
        receipt: b"receipt",
        outcomes: &outcomes,
    };
    let home = tempfile::tempdir().unwrap();
    let inputs = iroha_fs::OwnerDirectory::open(home.path())
        .unwrap()
        .create_private_child("inputs")
        .unwrap();
    for (installed, mode) in [
        (None, Mode::Complete),
        (Some(signed), Mode::Strict),
        (Some(signed), Mode::Custody),
        (Some(signed), Mode::Runtime),
        (Some(signed), Mode::Archive),
    ] {
        let made = materialize(
            "{}",
            at,
            &Files::new(),
            &escrow,
            &Wallet::new(),
            &[],
            installed,
            &inputs,
            mode,
        );
        assert_eq!(made.err(), Some(1750));
    }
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

/// A former ID keeps its controller but is no account. So the count of accounts without a
/// controller stays the count of protocol accounts, however many accounts were recovered.
#[test]
fn former_ids_do_not_count_as_controlled_accounts() {
    let count = |controllers: &[&str]| {
        let rows = |names: &[&str]| {
            let rows: Vec<_> = names.iter().map(|name| format!(r#""{name}":1"#)).collect();
            value(&format!(
                r#"{{"revert":{{}},"blocks":{{{}}}}}"#,
                rows.join(",")
            ))
            .unwrap()
        };
        let tables = json::Map::from([
            ("accounts".to_owned(), rows(&["a", "b", "protocol"])),
            ("account_controllers".to_owned(), rows(controllers)),
            ("account_aliases".to_owned(), rows(&["alias"])),
            ("assets".to_owned(), rows(&["one", "two"])),
        ]);
        count(&tables)
    };
    assert_eq!(count(&["a", "b"]), Ok([3, 2, 1, 2]));
    assert_eq!(count(&["a", "b", "old1", "old2", "old3"]), Ok([3, 2, 1, 2]));
    assert_eq!(count(&["a", "b", "protocol"]), Err(21));
}

#[test]
fn each_registered_multisig_account_counts_once() {
    let storage = concat!(
        r#"{"revert":{},"blocks":{"multisig/account/aa":[1],"multisig/account/bb":[2],"#,
        r#""multisig/reservation/cc":[3],"multisig/signatory/dd":[4],"other":[5]}}"#
    );
    assert_eq!(registered_accounts(storage), 2);
    assert_eq!(registered_accounts(r#"{"revert":{},"blocks":{}}"#), 0);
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
    publish(&out, 1, b"{}").unwrap();
    assert!(publish(&out, 1, b"changed").is_err());
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    assert_eq!(std::fs::read(out.join("state-review.json")).unwrap(), b"{}");
    assert!(super::super::run(&[], true).is_err());
}

#[test]
fn retained_decisions_and_both_definition_images_are_bound_to_the_source() {
    let plan = Projection {
        root: "2".to_owned(),
        definitions: r#"{"inactive":4,"new":6}"#.to_owned(),
    };
    let original = r#"{"revert":{},"blocks":{"closed":1}}"#;
    let root = r#"{"revert":null,"blocks":2}"#;
    let defs = r#"{"revert":{},"blocks":{"new":6,"inactive":4}}"#;
    let check = |history: &str, selection: &str, publications: &str| {
        let target = Parts::from([
            ("runtime_change_sets", Cow::Borrowed(history)),
            ("runtime_selection", Cow::Borrowed(selection)),
            ("runtime_definitions", Cow::Borrowed(publications)),
        ]);
        check_runtime_images(&target, original, &plan)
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
    // These are the undo images that a block would leave. No block made this State, and the
    // old selection in an undo image cannot be opened by the current release.
    for undo in [r#"{"value":1}"#, r#"{"value":2}"#, r#"{"value":3}"#, "{}"] {
        assert_eq!(
            check(original, &root.replace("null", undo), defs),
            Err(1283)
        );
    }
    assert_eq!(check(original, r#"{"blocks":2,"x":2}"#, defs), Err(1283));
    assert_eq!(check(original, root, &defs.replace('4', "3")), Err(1284));
    for undo in [
        r#"{"new":null}"#,
        r#"{"new":{"value":6}}"#,
        r#"{"inactive":null}"#,
        r#"{"new":null,"inactive":null}"#,
    ] {
        assert_eq!(
            check(original, root, &defs.replacen("{}", undo, 1)),
            Err(1285)
        );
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

#[test]
fn a_transaction_table_that_differs_from_the_archive_is_refused() {
    let budget = AllocationBudget::new(16 << 20);
    let id = |seed: u8| <[u8; 32]>::from(iroha_crypto::Hash::new([seed]));
    let table = |before: &[(u8, u64)], last: u8| {
        let before: BTreeMap<_, _> = before
            .iter()
            .map(|(seed, height)| (id(*seed), *height))
            .collect();
        let bytes = super::super::native_membership(&budget, 4, &before, &[id(last)]).unwrap();
        String::from_utf8(bytes).unwrap()
    };
    let archived = table(&[(1, 1), (2, 2), (3, 3)], 4);
    assert_eq!(same_transactions(Some(&archived), &archived), Ok(()));
    for (stored, difference) in [
        (table(&[(1, 1), (2, 2)], 4), "one old payment is missing"),
        (
            table(&[(1, 1), (2, 2), (3, 2)], 4),
            "one has another height",
        ),
        (
            table(&[(1, 1), (2, 2), (3, 3), (5, 3)], 4),
            "the archive does not hold one",
        ),
        (
            table(&[(1, 1), (2, 2), (3, 3)], 5),
            "the block at A holds another",
        ),
    ] {
        assert_eq!(
            same_transactions(Some(&stored), &archived),
            Err(54),
            "{difference}"
        );
    }
    assert_eq!(same_transactions(None, &archived), Err(53));
}
