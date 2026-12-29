use super::*;
use crate::migration::{
    commission,
    producer::native::{contracts::carry, offline_money},
    publish,
};
use iroha_core::runtime::lifecycle_activation::taira_migration::Request;
use sha2::{Digest as _, Sha256};
use std::{env, fs, path::PathBuf};

/// The execution tip of the captured State at 22,508, as the old release wrote it.
const STORED: &str = concat!(
    r#"{"revert":{"value":{"root_scope":{"kind":"global","value":null},"height":22507,"#,
    r#""creation_time_ms":1797979653450,"#,
    r#""iroha_hash":"hash:91C9D36E9721E80489BCB98D550E841F246B15519151A6ACA01D7E7F8E857AC7#8CE1","#,
    r#""core_hash":"488A33B36088597EAFB32917041EE136FBC10B54488E97E127DDC1761A79176D","#,
    r#""result":"166FA03A79BB984933475E4D489990A3054AA08BAF82F474BE90EE23A51F037E"}},"#,
    r#""blocks":{"root_scope":{"kind":"global","value":null},"height":22508,"#,
    r#""creation_time_ms":1797979802571,"#,
    r#""iroha_hash":"hash:1010A8517E041454C0869F1BFA96BBBE04B83769C45677941C83E15FE261902D#8E00","#,
    r#""core_hash":"60126762110AA537DB2F070F0AD73A2A770BB2CB3BE52421D83B70EBC9E80DFF","#,
    r#""result":"9BA04683A991D880649424198E4AB0945699AAF8071260A79211837D8F1E3333"}}"#,
);

fn image(height: u64, time_ms: u64, block: &str, core: &str, result: &str) -> String {
    let bytes = |text: &str| hex::decode(text).unwrap();
    let mut hash = [0; 32];
    hash.copy_from_slice(&bytes(block));
    let hash = iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(hash),
    );
    tip_image(
        height,
        time_ms,
        &json::to_json(&hash).unwrap(),
        &bytes(core),
        &bytes(result),
    )
}

#[test]
fn the_authenticated_tip_has_the_text_that_the_old_release_writes() {
    let previous = image(
        22_507,
        1_797_979_653_450,
        "91C9D36E9721E80489BCB98D550E841F246B15519151A6ACA01D7E7F8E857AC7",
        "488A33B36088597EAFB32917041EE136FBC10B54488E97E127DDC1761A79176D",
        "166FA03A79BB984933475E4D489990A3054AA08BAF82F474BE90EE23A51F037E",
    );
    let current = image(
        22_508,
        1_797_979_802_571,
        "1010A8517E041454C0869F1BFA96BBBE04B83769C45677941C83E15FE261902D",
        "60126762110AA537DB2F070F0AD73A2A770BB2CB3BE52421D83B70EBC9E80DFF",
        "9BA04683A991D880649424198E4AB0945699AAF8071260A79211837D8F1E3333",
    );
    assert_eq!(tip_cell(&previous, &current), STORED);
    assert_ne!(tip_cell(&current, &current), STORED);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_snapshot_with_another_schedule_than_the_certified_one_is_refused() {
    use iroha_data_model::sumeragi_finality::{
        SumeragiFinalityProof, taira_history::TairaOriginV1,
    };
    let bytes = crate::archive_fixture::proof(1);
    let genesis: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap();
    let origin = TairaOriginV1::authenticate(&genesis).unwrap();
    let certified = ConsensusSchedule::from_genesis_outcome(&origin.commitment().schedule).unwrap();
    let cell = |current: &ConsensusSchedule| {
        let current = json::to_json(current).unwrap();
        format!("{{\"revert\":null,\"blocks\":{current}}}")
    };
    same_schedule(&cell(&certified), &certified).unwrap();
    let other = same_schedule(&cell(&ConsensusSchedule::empty()), &certified);
    assert!(other.unwrap_err().to_string().contains("other voters"));
    assert!(same_schedule("{\"revert\":null}", &certified).is_err());
}

#[test]
fn another_value_2_than_the_signed_one_is_refused() {
    same_value([7; 32], [7; 32]).unwrap();
    let text = same_value([7; 32], [8; 32]).unwrap_err().to_string();
    assert!(text.contains(&hex::encode([7; 32])), "{text}");
    assert!(text.contains(&hex::encode([8; 32])), "{text}");
}

#[test]
fn the_command_takes_nine_arguments_and_the_optional_signed_choices() {
    for count in [0, 8, 11] {
        let args = vec!["1".to_owned(); count];
        assert_eq!(run(&args).unwrap_err().to_string(), USAGE, "{count}");
    }
    // The option comes first, with its folder. It counts as no argument.
    for (count, usage) in [(8, true), (9, false), (10, false), (11, true)] {
        let args = vec!["1".to_owned(); count];
        let option = [NODE_DIRECTORY, "/absent"].map(str::to_owned);
        for args in [args.clone(), [option.to_vec(), args].concat()] {
            let refusal = run(&args).unwrap_err().to_string();
            assert_eq!(refusal == USAGE, usage, "{count}: {refusal}");
        }
    }
}

/// Value 3 depends on the settings of the node, which may change after the signatures.
#[test]
fn another_value_3_than_the_signed_one_is_refused() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let root = signed.choices().carried.published_source;
    same_root(Some(&signed), root).unwrap();
    let mut other = root;
    other[0] ^= 1;
    let text = same_root(Some(&signed), other).unwrap_err().to_string();
    for part in [
        hex::encode(root),
        hex::encode(other),
        "NODE_CONFIG".to_owned(),
    ] {
        assert!(text.contains(&part), "{text}");
    }
    // Before the signatures there is nothing to compare with.
    same_root(None, other).unwrap();
}

/// The accepted list changes no byte of the converted State. So it has a digest of its own
/// among the values that the four seats compare.
#[test]
fn a_list_that_only_one_seat_has_shows_in_the_compared_values() {
    let row = |units| OfflineRemainder {
        scheme: [1; 32],
        asset: [2; 32],
        units,
    };
    let none = accepted_digest(&[]).unwrap();
    let one = accepted_digest(&[row(5_212)]).unwrap();
    assert_ne!(none, one);
    assert_ne!(one, accepted_digest(&[row(5_213)]).unwrap());
    assert_eq!(one, accepted_digest(&[row(5_212)]).unwrap());
}

/// The audited decisions of two blocks of the original network. Only value 3 needs them.
#[cfg(feature = "cut-run")]
fn decisions() -> [TairaSourceAnchorV1; 2] {
    use iroha_data_model::sumeragi_finality::{
        SumeragiFinalityProof, taira_history::TairaOriginV1,
    };
    let proof = |height| {
        let bytes = crate::archive_fixture::proof(height);
        norito::decode_canonical_with_limits::<SumeragiFinalityProof>(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .unwrap()
    };
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut history = origin.into_history();
    [proof(2), proof(3)].map(|proof| history.advance_with_source_anchor(&proof).unwrap())
}

/// An upload that stays in the archive. Its key wants to look like another line.
fn upload(key: &str, undo: bool) -> open_rows::Archived {
    open_rows::Archived {
        table: "contract_code_uploads",
        key: key.to_owned(),
        owner: "somebody".to_owned(),
        why: "an upload that was never finished",
        signed: true,
        undo,
        sha256: "14".repeat(32),
        kept: false,
        detail: String::new(),
    }
}

/// A conversion of the synthetic State with open offline money, without running it.
fn sample(snapshot: &[u8], signed: &SignedChoices, accepted: Vec<OfflineRemainder>) -> Converted {
    Converted {
        text: "{}".to_owned(),
        source_snapshot: hash(snapshot),
        converted_state: [12; 32],
        cut: signed.choices().source.clone(),
        reservations: TairaReservationCommitment {
            count: 87,
            sha256: [19; 32],
        },
        registry: reconstruct::Registry {
            accounts: 41,
            rows: 109,
            sha256: [20; 32],
        },
        compared: ledger::Compared {
            accounts: 4_528,
            multisig_accounts: 41,
            ..ledger::Compared::default()
        },
        monetary_rows: [21; 32],
        obligations: [22; 32],
        offline: offline_money::check_signed(snapshot, signed).unwrap(),
        returned: stakes::Settlement::default(),
        archived_proposals: vec!["13".repeat(32)],
        archived_rows: vec![upload("one", false)],
        accepted,
        #[cfg(feature = "cut-run")]
        decisions: decisions(),
    }
}

/// Ruling 57. The signed choices hold only the number and the digest of the refused triggers and
/// of the stopped sponsor rules. The run makes both lists again, and one that differs in either
/// value stops it.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn signed_choices_with_another_list_are_refused() {
    use iroha_adoption_import::taira_cut::SignedList;
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let made = sample(&snapshot, &signed, fixture::exact());
    let mut choices = signed.choices().clone();
    choices.carried.converted_state = made.converted_state;
    // An old State without a trigger and without a sponsor rule.
    let none = r#"{"revert":{},"blocks":{}}"#;
    let old = format!(
        r#"{{"world":{{"triggers":{{"data_triggers":{none},"pipeline_triggers":{none},"time_triggers":{none},"by_call_triggers":{none},"ids":{none},"contracts":{none}}},"fee_sponsor_programs":{none},"fee_sponsor_program_revisions":{none}}}}}"#
    );
    let outcomes = Outcomes::new();
    let check = |choices: &Choices| as_signed(&made, &old, &outcomes, choices);
    check(&choices).unwrap();
    let lists: [fn(&mut Choices) -> &mut SignedList; 2] = [
        |choices| &mut choices.refused_triggers,
        |choices| &mut choices.stopped_sponsorships,
    ];
    let changes: [fn(&mut SignedList); 2] = [|list| list.count += 1, |list| list.sha256[0] ^= 1];
    for list in lists {
        for change in changes {
            let mut other = choices.clone();
            change(list(&mut other));
            let said = check(&other).unwrap_err().to_string();
            assert!(said.contains("another list than this seat makes"), "{said}");
        }
    }
    // The two comparisons before it still hold.
    let mut other = choices.clone();
    other.source.block[0] ^= 1;
    let said = check(&other).unwrap_err().to_string();
    assert!(said.contains("another cut"), "{said}");
    let mut other = choices;
    other.carried.converted_state[0] ^= 1;
    let said = check(&other).unwrap_err().to_string();
    assert!(said.contains("converted_state differs"), "{said}");
}

/// The four seats compare `values.json`. The same State with another accepted list must give
/// another text there, and nothing but the two members of the list may differ.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn values_json_differs_between_two_seats_with_different_accepted_lists() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let exact = fixture::exact();
    let signed = fixture::signed(&snapshot, exact.clone());
    let compared = |accepted: Vec<OfflineRemainder>| {
        let made = sample(&snapshot, &signed, accepted);
        values(&made, Some([13; 32]), &Terms::default()).unwrap()
    };
    let own = compared(exact.clone());
    assert_eq!(compared(exact.clone()), own);

    let mut longer = exact.clone();
    longer.push(OfflineRemainder {
        scheme: [250; 32],
        ..exact[0]
    });
    let mut one_unit_more = exact.clone();
    one_unit_more[0].units += 1;
    for list in [Vec::new(), vec![exact[0]], longer, one_unit_more] {
        let other = compared(list);
        let [mut ours, mut theirs] = [&own, &other].map(|text| reconstruct::parts(text).unwrap());
        for name in ["accepted_offline_money", "accepted_offline_money_sha256"] {
            let ours = ours.remove(name).unwrap();
            assert_ne!(ours, theirs.remove(name).unwrap(), "{name}");
        }
        assert_eq!(ours, theirs);
    }
}

/// Surface registry and local settings differences that the root may not reveal.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn values_json_shows_the_registry_and_the_settings_that_value_3_does_not_cover() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let made = || sample(&snapshot, &signed, Vec::new());
    let text = |made: &Converted, terms: &Terms| values(made, Some([13; 32]), terms).unwrap();
    let own = text(&made(), &Terms::default());
    for part in [
        r#""multisig_registrations":109"#,
        &format!(
            r#""multisig_registrations_sha256":"{}""#,
            hex::encode([20; 32])
        ),
        r#""accounts":4528"#,
        r#""multisig_accounts":41"#,
        r#""registered_multisig_accounts":41"#,
        &format!(r#""monetary_rows":"{}""#, hex::encode([21; 32])),
        &format!(r#""obligations":"{}""#, hex::encode([22; 32])),
        &format!(r#""archived_proposals":["{}"]"#, "13".repeat(32)),
        r#""archived_rows":1,"archived_rows_sha256":""#,
    ] {
        assert!(own.contains(part), "{part}: {own}");
    }
    let changes: [fn(&mut Converted); 8] = [
        |made| made.monetary_rows[0] ^= 1,
        |made| made.obligations[0] ^= 1,
        |made| made.registry.rows -= 1,
        |made| made.registry.accounts -= 1,
        |made| made.registry.sha256[0] ^= 1,
        |made| made.archived_proposals.clear(),
        |made| made.archived_rows.clear(),
        |made| made.archived_rows[0].sha256.replace_range(..1, "2"),
    ];
    for change in changes {
        let mut other = made();
        change(&mut other);
        assert_ne!(text(&other, &Terms::default()), own);
    }
    for terms in [
        Terms {
            chain_discriminant: Some(TAIRA_DISCRIMINANT),
            ..Terms::default()
        },
        Terms {
            missing_folders: vec!["nexus.registry.manifest_directory"],
            ..Terms::default()
        },
    ] {
        assert_ne!(text(&made(), &terms), own);
    }
}

/// The new State does not hold these proposals, so the printed lines must name them.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn every_archived_proposal_has_a_line_and_the_last_line_has_their_number() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let mut made = sample(&snapshot, &signed, Vec::new());
    made.archived_proposals.push("27".repeat(32));
    assert_eq!(
        made.archived_proposals(),
        [
            format!("archived_proposal={}", "13".repeat(32)),
            format!("archived_proposal={}", "27".repeat(32)),
            "archived_proposals=2".to_owned(),
        ]
    );
    made.archived_proposals.clear();
    assert_eq!(made.archived_proposals(), ["archived_proposals=0"]);
}

/// The lines are sorted, a key stays inside its quotes, and the digest covers every line.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn every_archived_row_has_a_line_and_the_last_line_has_their_number_and_digest() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let mut made = sample(&snapshot, &signed, Vec::new());
    made.archived_rows = vec![upload("two\"\narchived_row", true), upload("one", false)];
    let line = |key: &str, image: &str| {
        format!(
            "archived_row table=contract_code_uploads key=\"{key}\" owner=\"somebody\" \
             image={image} sha256={} reason=\"an upload that was never finished\"",
            "14".repeat(32)
        )
    };
    let lines = [
        line("one", "present"),
        line(r#"two\"\narchived_row"#, "before"),
    ];
    let digest = hex::encode(hash(format!("{}\n{}\n", lines[0], lines[1]).as_bytes()));
    let printed = made.archived_rows();
    assert_eq!(printed[..2], lines);
    assert_eq!(
        printed[2..],
        [format!("archived_rows=2 archived_rows_sha256={digest}")]
    );
    let text = values(&made, None, &Terms::default()).unwrap();
    let values = format!(r#""archived_rows":2,"archived_rows_sha256":"{digest}""#);
    assert!(text.contains(&values), "{text}");

    // A row that the new State has too, and words of a stranger behind the reason.
    made.archived_rows = vec![open_rows::Archived {
        kept: true,
        detail: "contract=\"\narchived_row".to_owned(),
        ..upload("one", false)
    }];
    assert_eq!(
        made.archived_rows()[0],
        format!(
            r#"{} also_in_the_new_state=yes detail="contract=\"\narchived_row""#,
            line("one", "present")
        )
    );
    made.archived_rows.clear();
    let nothing = hex::encode(hash(b""));
    assert_eq!(
        made.archived_rows(),
        [format!("archived_rows=0 archived_rows_sha256={nothing}")]
    );
}

/// The signed list of refused triggers leaves out what does not go on. Only a trigger of the
/// present image counts, and no row of another table.
#[test]
#[cfg_attr(
    feature = "cut-run",
    ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"
)]
fn only_the_present_triggers_of_the_list_are_archived_triggers() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let signed = fixture::signed(&snapshot, fixture::exact());
    let mut made = sample(&snapshot, &signed, Vec::new());
    assert_eq!(made.archived_triggers(), BTreeSet::new());
    let trigger = |key: &str, undo: bool| open_rows::Archived {
        table: "triggers",
        ..upload(key, undo)
    };
    made.archived_rows = vec![
        trigger("time_triggers/before", true),
        trigger("data_triggers/now", false),
        upload("time_triggers/upload", false),
    ];
    let present = BTreeSet::from(["data_triggers/now".to_owned()]);
    assert_eq!(made.archived_triggers(), present);
}

/// A row that only the list has, only the comparison has, twice in the list, with another digest
/// or image, under the wrong heading, or beside another contract. Each one stops the conversion.
#[test]
fn a_list_of_archived_rows_that_the_comparison_does_not_find_is_refused() {
    let row = |key: &str, undo: bool| place(&upload(key, undo));
    let found = BTreeSet::from([row("one", false), row("two", true)]);
    let list = || vec![upload("two", true), upload("one", false)];
    same_rows(&list(), &found).unwrap();
    same_rows(&[], &BTreeSet::new()).unwrap();

    let mut more = list();
    more.push(upload("three", false));
    let mut twice = list();
    twice.push(upload("one", false));
    let mut image = list();
    image[0].undo = false;
    let mut digest = list();
    digest[1].sha256.replace_range(..1, "2");
    // The page would say that the new State holds this row too.
    let mut heading = list();
    heading[1].kept = true;
    let mut contract = list();
    contract[1].detail = "contract=other".to_owned();
    // What a person needs beside a row is no matter of the comparison.
    let mut words = list();
    words[1].detail = "approvals=2".to_owned();
    same_rows(&words, &found).unwrap();
    for (list, about) in [
        (heading, "2: contract_code_uploads \"one\""),
        (contract, "2: contract_code_uploads \"one\""),
        (
            vec![upload("one", false)],
            "1: contract_code_uploads \"two\"",
        ),
        (more, "3: contract_code_uploads \"three\""),
        (twice, "3"),
        (image, "2: contract_code_uploads \"two\""),
        (digest, "2: contract_code_uploads \"one\""),
    ] {
        assert_eq!(
            same_rows(&list, &found).unwrap_err().to_string(),
            format!(
                "open_rows_refused=the comparison finds 2 rows that stay in the archive, but \
                 the list has {about}"
            )
        );
    }
}

/// Compare the selected address network and any missing registry folder.
#[cfg(feature = "cut-run")]
#[test]
fn the_terms_that_no_cell_holds_come_from_the_settings_of_the_seat() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("config.toml");
    let of = |more: &str| {
        let chain = iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1;
        let text = format!("chain = \"{chain}\"\nchain_discriminant = 369\n{more}");
        fs::write(&file, text).unwrap();
        terms(&settings(&file, None).unwrap()).unwrap()
    };
    let own = of("");
    assert_eq!(own.chain_discriminant, Some(TAIRA_DISCRIMINANT));
    assert!(own.missing_folders.is_empty());
    let absent = folder.path().join("absent");
    let named = of(&format!(
        "[nexus.registry]\nmanifest_directory = '{}'\n",
        absent.display()
    ));
    assert_eq!(named.missing_folders, ["nexus.registry.manifest_directory"]);
}

#[cfg(unix)]
fn private(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// Start with a State whose account projection, trigger report and stake settlement succeed.
/// Only the wallet ledger is absent unless the caller supplies the open schemes.
#[cfg(unix)]
fn money_snapshot(height: u64, money: Option<&offline_money::fixture::World>) -> Vec<u8> {
    use iroha_adoption_import::{decode_retired_literal, retired_controller};
    use iroha_data_model::{
        Registrable,
        account::AccountDetails,
        asset::{AssetBalancePolicy, AssetDefinition},
        sccp::escrow::sccp_taira_xor_asset_definition_id,
    };
    use norito::json::{Map, Value};

    fn blocks<'a>(world: &'a mut Map, table: &str) -> &'a mut Map {
        world
            .get_mut(table)
            .unwrap()
            .get_mut("blocks")
            .unwrap()
            .as_object_mut()
            .unwrap()
    }

    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut state: Value = json::from_str(&inventory::fixture::bare().source).unwrap();
    let tip = norito::json!({"revert":null, "blocks":{"height":height, "creation_time_ms":1}});
    state
        .as_object_mut()
        .unwrap()
        .insert("native_execution_tip".into(), tip);
    let world = state.get_mut("world").unwrap().as_object_mut().unwrap();
    let fee = sccp_taira_xor_asset_definition_id();
    let fees = norito::json!({"root_fees_v1":{"payload":{"fee_asset_id":fee}}});
    *world
        .get_mut("parameters")
        .unwrap()
        .get_mut("blocks")
        .unwrap() = norito::json!({"custom":fees});
    world.remove("kagemusha_wallet_ledger").unwrap();
    if let Some(money) = money {
        let members = money.members();
        let table = |name: &str| json::from_str::<Value>(&members[name]).unwrap();
        let definitions = table("asset_definitions");
        let assets = table("assets");
        // The wallet fixture needs only the asset names. The account projection also reads
        // the owner and a complete asset definition in both images of the reserve.
        for (bucket, amount) in assets["blocks"].as_object().unwrap() {
            let (id, owner) = bucket.split_once('#').unwrap();
            let old = decode_retired_literal(owner, TAIRA_DISCRIMINANT).unwrap();
            let account = retired_controller(&old).unwrap().account_id().unwrap();
            let details = AccountDetails::new(Default::default(), None, None, Vec::new());
            blocks(world, "accounts").insert(owner.to_owned(), json::to_value(&details).unwrap());
            let name = definitions["blocks"][id]["name"].as_str().unwrap();
            let asset = AssetDefinition::numeric(
                id.parse().unwrap(),
                name,
                AssetBalancePolicy::Global,
                None,
            )
            .build(&account);
            let mut record = json::to_value(&asset).unwrap();
            *record.get_mut("owned_by").unwrap() = Value::String(owner.to_owned());
            *record.get_mut("total_quantity").unwrap() = amount.clone();
            blocks(world, "asset_definitions").insert(id.to_owned(), record);
            blocks(world, "assets").insert(bucket.clone(), amount.clone());
        }
        world.insert(
            "kagemusha_wallet_ledger".into(),
            table("kagemusha_wallet_ledger"),
        );
    }
    json::to_vec(&state).unwrap()
}

/// An unreadable wallet must stop conversion before any stake or archive processing.
#[cfg(unix)]
#[test]
fn open_money_is_checked_before_the_archive_and_before_any_table() {
    // A broken account table must not mask the wallet refusal.
    for snapshot in [
        br#"{"world":{"accounts":{}}}"#.to_vec(),
        money_snapshot(22_508, None),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        private(&root);
        publish(&root.join(SNAPSHOT), &snapshot).unwrap();
        let absent = root.join("absent");
        let seat = Seat {
            archive: &absent,
            height: 22_508,
            block: [1; 32],
            result: [2; 32],
            snapshot: &root,
            local: &root,
            release: &absent,
        };
        let source = reconstruct::parts(str::from_utf8(&snapshot).unwrap()).unwrap();
        let world = reconstruct::parts(&source["world"]).unwrap();
        let expected = offline_money::Tables::of(&world).err().unwrap().to_string();
        let text = convert(&seat, Accepted::Nothing).err().unwrap().to_string();
        assert_eq!(text, expected);
    }
}

/// The real case: 52.12 and 1 are open. Without a list the text of the money check arrives here
/// unchanged. With the exact amounts, the money-only snapshot fails the account check,
/// and the complete snapshot reaches the missing archive.
#[cfg(unix)]
#[test]
fn open_money_stops_the_conversion_unless_its_exact_amount_is_accepted() {
    use offline_money::fixture;
    let money = fixture::open_world().0;
    for (snapshot, complete) in [
        (money.snapshot(), false),
        (money_snapshot(7, Some(&money)), true),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        private(&root);
        publish(&root.join(SNAPSHOT), &snapshot).unwrap();
        let absent = root.join("absent");
        let seat = Seat {
            archive: &absent,
            height: 7,
            block: [1; 32],
            result: [2; 32],
            snapshot: &root,
            local: &root,
            release: &absent,
        };
        let check_next = |text: &str| {
            assert!(!text.contains("offline_money"), "{text}");
            if complete {
                assert!(text.contains(absent.to_str().unwrap()), "{text}");
            } else {
                assert_eq!(text, "source_state_refused=18");
            }
        };
        let open = "offline_money_refused=1711";
        let first = || {
            let list = accepted_on_file(&root).unwrap();
            let refusal = convert(&seat, Accepted::Unsigned(&list)).err().unwrap();
            refusal.to_string()
        };
        let text = first();
        assert!(text.starts_with(open), "{text}");
        assert!(text.contains("open_units=5212 accepted_units=0"), "{text}");
        let rows = fixture::file(&fixture::exact());
        publish(&root.join(offline_money::RECORD), rows.as_bytes()).unwrap();
        let text = first();
        check_next(&text);

        // The file still accepts both amounts. The signed list decides, and it is empty.
        let again = |rows| {
            let signed = fixture::signed(&snapshot, rows);
            reproduce(&seat, &signed).err().unwrap().to_string()
        };
        let text = again(Vec::new());
        assert!(text.starts_with(open), "{text}");
        let text = again(fixture::exact());
        check_next(&text);
    }
}

/// The seat of a rehearsal, from the environment. No path or height is in the code.
struct Rehearsal {
    archives: Vec<PathBuf>,
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
    snapshot: PathBuf,
    local: PathBuf,
}

impl Rehearsal {
    fn from_env() -> Self {
        let get = |name: &str| env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        Self {
            // One folder for each seat, separated by a colon.
            archives: env::split_paths(&get("TAIRA_CUT_ARCHIVES")).collect(),
            height: get("TAIRA_CUT_HEIGHT").parse().unwrap(),
            block: digest(&get("TAIRA_CUT_BLOCK")).unwrap(),
            result: digest(&get("TAIRA_CUT_RESULT")).unwrap(),
            snapshot: get("TAIRA_CUT_SNAPSHOT").into(),
            local: get("TAIRA_CUT_LOCAL").into(),
        }
    }

    /// Convert with a receipt that nobody signed. It enters the State as opaque bytes, and
    /// only [`Source::verify`] and the node compare it with the four signatures.
    fn convert(&self, archive: &Path) -> (Converted, Source) {
        let seat = Seat {
            archive,
            height: self.height,
            block: self.block,
            result: self.result,
            snapshot: &self.snapshot,
            local: &self.local,
            release: Path::new("unused"),
        };
        let list = accepted_on_file(&self.local).unwrap();
        assemble(&seat, Accepted::Unsigned(&list), |cut, input, committee| {
            let (draft, _, _) = reconstruct::runtime_draft(input, cut.height, committee)
                .map_err(|code| format!("runtime draft refused ({code})"))?;
            let state = reconstruct::parts(input).unwrap();
            let world = reconstruct::parts(&state["world"]).unwrap();
            Ok(commission::Approved {
                request: Request::for_cut(
                    &draft,
                    committee,
                    iroha_core::runtime::lifecycle_activation::taira_migration::SourceCut {
                        height: cut.height,
                        block: cut.block,
                        snapshot_sha256: cut.snapshot_sha256,
                    },
                    [3; 32],
                    [4; 32],
                    [5; 32],
                )?,
                receipt: b"synthetic receipt of a rehearsal".to_vec(),
                outcomes: carry::retain_all(
                    &world["contract_code"],
                    &world["contract_manifests"],
                    &world["contract_instances"],
                    &world["contract_subject_bindings"],
                )
                .map_err(|refusal| refusal.to_string())?,
            })
        })
        .unwrap_or_else(|error| panic!("{}: {error}", archive.display()))
    }

    /// Convert another old State at the same block. The second derivation of the conversion must
    /// accept the result.
    #[cfg(unix)]
    fn convert_state(&mut self, archive: &Path, state: String) -> Converted {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap();
        private(&path);
        publish(&path.join(SNAPSHOT), state.as_bytes()).unwrap();
        drop(state);
        self.snapshot = path;
        let (made, source) = self.convert(archive);
        let target = reconstruct::parts(&made.text).unwrap();
        let world = reconstruct::parts(&target["world"]).unwrap();
        let compared = reconstruct::verify_unsigned(
            str::from_utf8(&source.snapshot).unwrap(),
            &target["sccp"],
            &world,
            made.cut.height,
            &source.approved.request,
            &source.approved.outcomes,
            &source.committee,
            &source.inputs,
        );
        assert_eq!(compared.map_err(|refusal| refusal.to_string()), Ok(()));
        made
    }
}

/// Two seats hold proofs with different certificates, and one of them may hold the block store
/// of the old release instead of exported proofs. All get the same converted State.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn every_seat_converts_its_own_store_to_the_same_bytes() {
    let rehearsal = Rehearsal::from_env();
    assert!(rehearsal.archives.len() > 1, "name two archives");
    let made: Vec<_> = rehearsal
        .archives
        .iter()
        .map(|archive| rehearsal.convert(archive).0)
        .collect();
    let again = rehearsal.convert(&rehearsal.archives[0]).0;
    for other in made.iter().skip(1).chain([&again]) {
        assert_eq!(made[0].source_snapshot(), other.source_snapshot());
        assert_eq!(made[0].converted_state(), other.converted_state());
        assert_eq!(made[0].cut(), other.cut());
        assert_eq!(made[0].reservations(), other.reservations());
        assert_eq!(made[0].registry, other.registry);
        assert_eq!(made[0].compared, other.compared);
        assert_eq!(made[0].monetary_rows, other.monetary_rows);
        assert_eq!(made[0].obligations, other.obligations);
    }
    let digest: [u8; 32] = Sha256::digest(made[0].bytes()).into();
    assert_eq!(digest, made[0].converted_state());
    eprintln!("{}", values(&made[0], None, &Terms::default()).unwrap());
}

/// Nobody signed the receipt of a rehearsal, so the real comparison must refuse it (1336). It
/// stops there. This does not show that the checks after the receipt pass: see the next test.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn an_unsigned_receipt_is_the_first_difference_of_a_converted_state() {
    let rehearsal = Rehearsal::from_env();
    let (made, source) = rehearsal.convert(&rehearsal.archives[0]);
    let text = source.verify(&made).unwrap_err().to_string();
    assert!(text.contains("1336"), "{text}");
}

/// The lanes, the contracts, the triggers, the storage rows and the runtime are compared after
/// the receipt. They must all agree, also on a thread that has entered another network.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn the_receipt_is_the_only_difference_of_a_converted_state() {
    let rehearsal = Rehearsal::from_env();
    let (made, source) = rehearsal.convert(&rehearsal.archives[0]);
    // The rehearsal searches this file for old account texts. Nothing else reads it.
    if let Some(path) = env::var_os("TAIRA_CUT_WRITE") {
        publish(&PathBuf::from(path), made.bytes()).unwrap();
    }
    let target = reconstruct::parts(&made.text).unwrap();
    let world = reconstruct::parts(&target["world"]).unwrap();
    let _other = ChainDiscriminantGuard::enter(753);
    let compared = reconstruct::verify_unsigned(
        str::from_utf8(&source.snapshot).unwrap(),
        &target["sccp"],
        &world,
        made.cut.height,
        &source.approved.request,
        &source.approved.outcomes,
        &source.committee,
        &source.inputs,
    );
    assert_eq!(compared.map_err(|refusal| refusal.to_string()), Ok(()));
}

/// Both readers of the comparison agree on every real row, and one changed row is found. A real
/// State has permissions and names that no synthetic one has.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn the_real_states_agree_until_one_balance_or_one_permission_changes() {
    let rehearsal = Rehearsal::from_env();
    let archive = &rehearsal.archives[0];
    let (made, source) = rehearsal.convert(archive);
    let walked = archive::walk(
        &archive::Archive::open(archive, rehearsal.height).unwrap(),
        rehearsal.height,
        rehearsal.block,
        rehearsal.result,
    )
    .unwrap();
    let required = walked.consensus.obligations().unwrap();
    let npos = walked.consensus.projection_bytes().unwrap();
    let _other = ChainDiscriminantGuard::enter(753);
    let old = str::from_utf8(&source.snapshot).unwrap();
    let compare = |old: &str| inventory::compare(old, &made.text, &required, &npos);
    let found = compare(old).unwrap();
    assert_eq!(found.money, made.monetary_rows);
    assert_eq!(found.obligations, made.obligations);
    for line in &found.lines {
        eprintln!("{line}");
    }
    eprintln!("monetary_rows={}", hex::encode(found.money));
    eprintln!("obligations={}", hex::encode(found.obligations));

    // Change the first current row of a table: put a digit before a balance, or a letter behind
    // the name of a permission.
    for (table, from, to, code) in [
        ("assets", "\":\"", "\":\"1", "1745"),
        (
            "account_permissions",
            "\"name\":\"Can",
            "\"name\":\"Cans",
            "1759",
        ),
    ] {
        let state = reconstruct::parts(old).unwrap();
        let world = reconstruct::parts(&state["world"]).unwrap();
        let images = reconstruct::parts(&world[table]).unwrap();
        let rows = images["blocks"].as_ref();
        let changed = old.replacen(rows, &rows.replacen(from, to, 1), 1);
        assert_ne!(changed, old);
        let refusal = compare(&changed).unwrap_err().to_string();
        assert!(refusal.contains(code), "{table}: {refusal}");
    }
}

/// The complete conversion with acts that no captured State has: an account bonds with a
/// validator of the genesis and asks for a part of it back, and another one registers as a
/// validator. The cut pays both. So the accounts, balances and obligations are those of the
/// same State without the acts, and the comparison without converters accepts the result.
#[cfg(unix)]
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn stakes_of_others_go_back_in_the_complete_conversion() {
    use inventory::stake_acts::{able, staked};
    let mut rehearsal = Rehearsal::from_env();
    let archive = rehearsal.archives[0].clone();
    let (plain, source) = rehearsal.convert(&archive);
    let digests = |made: &Converted| (made.monetary_rows, made.obligations, made.reservations());
    let (expected, compared) = (digests(&plain), plain.compared);
    let nothing = "returned_stakes=0 withdrawals=0 removed_validators=0 returned_sum=0 ";
    assert!(plain.returned_stakes()[0].starts_with(nothing));
    // The original network has one open multisig proposal, and every one ends with the cut.
    let [proposal] = &plain.archived_rows[..] else {
        panic!("another list than the reviewed one")
    };
    assert!(proposal.key.starts_with("multisig/proposal/"));
    drop(plain);

    let old = String::from_utf8(source.snapshot).unwrap();
    let actors = able(&old);
    for last_block in [false, true] {
        let made = rehearsal.convert_state(&archive, staked(&old, &actors, last_block));
        let lines = made.returned_stakes();
        for line in &lines {
            eprintln!("{line}");
        }
        assert_eq!(lines.len(), 4);
        let counts = "returned_stakes=2 withdrawals=1 removed_validators=1 returned_sum=4 ";
        assert!(lines[3].starts_with(counts), "{}", lines[3]);
        assert_eq!(digests(&made), expected);
        assert_eq!(made.compared, compared);
    }
}

/// Ordinary accounts leave one row of every kind in the captured State, before A or in A. Each
/// row goes on or is in the list, and the supply of every asset stays. The comparison without
/// converters has read every row of the result, so this test looks at the numbers only.
#[cfg(unix)]
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn rows_of_ordinary_accounts_go_on_in_the_complete_conversion() {
    use inventory::{open_acts::opened, stake_acts::able, work_acts::ended};
    let mut rehearsal = Rehearsal::from_env();
    let archive = rehearsal.archives[0].clone();
    let (plain, source) = rehearsal.convert(&archive);
    let (obligations, compared) = (plain.obligations, plain.compared);
    drop(plain);

    let old = String::from_utf8(source.snapshot).unwrap();
    let actors = able(&old);
    let accounts = [actors.staker.as_str(), actors.late.as_str()];
    // The escrow and the vault of the bond are new accounts. The first one gets a balance.
    let expected = ledger::Compared {
        accounts: compared.accounts + 2,
        protocol_accounts: compared.protocol_accounts + 2,
        balances: compared.balances + 1,
        ..compared
    };
    for (last_block, archived) in [(false, 10), (true, 11)] {
        // The open multisig proposal of the network, then the triggers, the attempt and the
        // programs.
        let archived = archived + 1 + ended(last_block)[0];
        let acted = opened(&old, accounts, last_block, false, false);
        let made = rehearsal.convert_state(&archive, acted);
        let lines = made.archived_rows();
        for line in &lines {
            eprintln!("{line}");
        }
        let counts = format!("archived_rows={archived} archived_rows_sha256=");
        assert!(lines[archived].starts_with(&counts), "{}", lines[archived]);
        assert_eq!(made.compared, expected);
        assert_eq!(made.obligations, obligations);
    }
}
