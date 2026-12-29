//! The whole table at once: what goes on, what stays, and what stops it. All accounts are
//! synthetic.
use super::{
    tests::{fixture, under},
    *,
};
use crate::migration::producer::native::reconstruct::Parts;
use iroha_crypto::{Algorithm, HashOf, KeyPair, blake3_256, sha256};
use iroha_data_model::{
    NetworkId,
    asset::{fi_link::AssetFiLinkV1, uid::AssetUidPolicyReaderV1},
    sccp::escrow::sccp_taira_xor_asset_definition_id as asset,
    smart_contract::ContractAddress,
};
use iroha_model_base::topology::DataSpaceId;
use ivm_abi::{
    pointer_abi::{PointerType, encode_tlv},
    state_value::{StateValueAtomV1 as Atom, StateValueRecordV1},
};
use std::path::Path;

/// The account ID of the original release around its embedded controller.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct Embedded(AccountController);
impl norito::SerializePayload for Embedded {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, w)
    }
}

fn frame(old: &AccountController) -> Vec<u8> {
    norito::encode_canonical(&Embedded(old.clone())).unwrap()
}

fn new_frame(old: &AccountController) -> Vec<u8> {
    norito::encode_canonical(&old.account_id().unwrap()).unwrap()
}

fn record(kind: PointerType, bytes: &[u8]) -> Vec<u8> {
    norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: [7; 32],
        atoms: vec![Atom::Pointer(encode_tlv(kind, bytes).unwrap())],
    })
    .unwrap()
}

fn path(text: &str) -> StatePath {
    text.parse().unwrap()
}

fn undo(value: &[u8]) -> Option<Before> {
    Some(Before {
        value: value.to_vec(),
    })
}

/// The rows of the release itself in a finished table that hold an original account in any form,
/// also as a digest, outside of what a caller chose.
fn mentioned(table: &Storage, ids: &Addresses, sources: &Sources) -> Vec<StatePath> {
    let rekey = Rekey::new(ids, std::iter::empty()).unwrap();
    let traces = rekey.with(&sources.pinned).traces().unwrap();
    let now = table.blocks.iter().map(|(at, row)| (at, Some(&row[..])));
    let undo = table.revert.iter();
    let undo = undo.map(|(at, row)| (at, row.as_ref().map(|row| &row.value[..])));
    now.chain(undo)
        .filter(|(at, row)| contract(at).is_none() && traces.mentions(at, *row))
        .map(|(at, _)| at.clone())
        .collect()
}

/// One conversion. In these tests the digests of the accounts are searched as well.
fn run(table: &Storage, ids: &Addresses, sources: &Sources) -> Result<Converted, Failed> {
    let converted = convert_rows(&json::to_json(table).unwrap(), ids, sources)?;
    let found = mentioned(&converted.storage, ids, sources);
    assert!(found.is_empty(), "{found:?}");
    Ok(converted)
}

fn refused(table: &Storage, ids: &Addresses) -> Failed {
    run(table, ids, &Sources::default()).err().unwrap()
}

/// The rows that nobody converts: the path, whether it is an undo row, and whether it stays in
/// the archive.
fn left(converted: &Converted) -> Vec<(&str, bool, bool)> {
    let rows = converted.left.iter();
    rows.map(|left| (left.path.as_ref(), left.undo, left.stay.is_some()))
        .collect()
}

/// Anybody can store a text or bytes in most contracts. Such a row stops nothing, and every
/// other row of the same contract moves.
#[test]
fn a_contract_row_without_a_rule_goes_on_byte_for_byte_in_both_images() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, ids, [user, ..]) = fixture();
    let contract = hex::encode(Hash::new("contract-1").as_ref());
    let at = |name: &str| path(&format!("sc/{contract}/{name}"));
    let owner = record(PointerType::AccountId, &frame(&user));
    // A text with an original address, a text that is no record, and an account inside bytes.
    let words = record(PointerType::Blob, text(&user).unwrap().as_bytes());
    let hidden = record(PointerType::Blob, &frame(&user));
    for (name, value) in [
        ("Hidden", &hidden),
        ("Owner", &owner),
        ("Words", &words),
        ("Broken", &vec![1, 2, 3]),
    ] {
        table.blocks.insert(at(name), value.clone());
    }
    // The last block changed one of them. Its earlier value alone would be no problem.
    table.revert.insert(at("Words"), undo(&owner));
    table.revert.insert(at("Hidden"), None);
    // Only the image before the last block has this one.
    table.revert.insert(at("Gone"), undo(&words));

    let converted = run(&table, &ids, &Sources::default()).unwrap();
    let names = ["Broken", "Hidden", "Words", "Gone", "Words"].map(|name| at(name).to_string());
    let expected: Vec<_> = names
        .iter()
        .map(String::as_str)
        .zip([false, false, false, true, true])
        .map(|(name, undo)| (name, undo, false))
        .collect();
    assert_eq!(left(&converted), expected);
    let new = &converted.storage;
    for name in ["Hidden", "Words", "Broken"] {
        assert_eq!(new.blocks[&at(name)], table.blocks[&at(name)], "{name}");
    }
    let moved = record(PointerType::AccountId, &new_frame(&user));
    assert_eq!(new.blocks[&at("Owner")], moved);
    assert_eq!(new.revert[&at("Words")].as_ref().unwrap().value, owner);
    assert_eq!(new.revert[&at("Gone")].as_ref().unwrap().value, words);
    assert!(new.revert[&at("Hidden")].is_none());
    // Only the one row with a rule counts.
    assert_eq!(converted.summary.contract_rows, 1);
    // The digest of the list is the one of the original value.
    let sum = Archived::digest(&json::to_json(&words).unwrap());
    assert_eq!(converted.left[2].sha256, sum);
    assert_eq!(
        converted.left[4].sha256,
        Archived::digest(&json::to_json(&owner).unwrap())
    );
}

/// Two keys of a map that would become one stay two, in one image and over both.
#[test]
fn two_contract_rows_never_become_one() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (table, ids, [user, ..]) = fixture();
    let key = |frame: &[u8]| {
        let key = hex::encode(record(PointerType::AccountId, frame));
        path(&format!("sc/aa/Wallets/{key}"))
    };
    let (old, new) = (key(&frame(&user)), key(&new_frame(&user)));
    let note = record(PointerType::Blob, b"note");
    // The new form in an old row is nothing that the original release wrote, so it stays. Then
    // the other row cannot move there.
    let plain = |converted: &Converted| {
        let blocks = &converted.storage.blocks;
        (blocks.contains_key(&old), blocks.contains_key(&new))
    };
    let mut both = fixture().0;
    both.blocks.insert(old.clone(), note.clone());
    both.blocks.insert(new.clone(), note.clone());
    let converted = run(&both, &ids, &Sources::default()).unwrap();
    assert_eq!(plain(&converted), (true, true));
    assert_eq!(converted.left.len(), 2);
    // The last block removed the one, and the other one is still there.
    let mut later = fixture().0;
    later.blocks.insert(new.clone(), note.clone());
    later.revert.insert(old.clone(), undo(&note));
    let converted = run(&later, &ids, &Sources::default()).unwrap();
    assert!(converted.storage.revert.contains_key(&old));
    assert_eq!(converted.left.len(), 2);
    // The other way round.
    let mut earlier = fixture().0;
    earlier.blocks.insert(old.clone(), note.clone());
    earlier.revert.insert(new.clone(), undo(&note));
    let converted = run(&earlier, &ids, &Sources::default()).unwrap();
    assert_eq!(plain(&converted), (true, false));
    assert_eq!(converted.left.len(), 2);
    // Alone, the row moves.
    let mut alone = table;
    alone.blocks.insert(old.clone(), note);
    let converted = run(&alone, &ids, &Sources::default()).unwrap();
    assert_eq!(plain(&converted), (false, true));
    assert!(converted.left.is_empty());
}

/// The path is in the refusal, for every row at once. The rows of contracts are not in it.
#[test]
fn a_native_row_that_stops_the_conversion_is_named_by_its_path() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, ids, [user, ..]) = fixture();
    let account = text(&user).unwrap();
    for (at, value) in [
        ("future/row", vec![1]),
        ("lc/words", account.clone().into_bytes()),
        ("sc/aa/Broken", vec![1]),
        ("sorafs_orderbook_policy_v1", vec![1]),
    ] {
        table.blocks.insert(path(at), value);
    }
    table.revert.insert(path("sns/records/1/aa"), undo(&[1]));
    let expected = [
        ("future/row", 1619),
        ("lc/words", 1612),
        ("sns/records/1/aa", 1608),
        ("sorafs_orderbook_policy_v1", 1620),
    ];
    let rows = expected.map(|(at, code)| (path(at), code));
    let failed = refused(&table, &ids);
    assert_eq!(failed, Failed::Rows(rows.to_vec()));
    assert_eq!(failed.code(), 1619);
    let raw = json::to_json(&table).unwrap();
    assert_eq!(convert(&raw, &ids), Err(1619));
    let lines = blocked(&raw, &ids, &Sources::default());
    assert_eq!(lines.len(), 4);
    for (line, (at, code)) in lines.iter().zip(expected) {
        let start = format!("{code} in smart_contract_state, row {at}: ");
        assert!(line.starts_with(&start), "{line}");
        assert!(!line.contains(&account), "{line}");
    }
}

/// A kind of the archive leaves both images, and nothing of it is lost from the list.
#[test]
fn a_row_of_the_archive_is_in_no_image_of_the_new_state() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, ids, _) = fixture();
    let plain = run(&table, &ids, &Sources::default()).unwrap();
    let plain = json::to_json(&plain.storage).unwrap();
    for (name, now, before) in [
        ("sealed_tx_commitment_aa", Some(1), Some(Some(2))),
        ("sealed_tx_commitment_bb", Some(3), Some(None)),
        ("sorafs_repair_task_v1_aa", Some(4), None),
        ("retail_day_identity_v1/aa", None, Some(Some(5))),
        ("retail_day_identity_v1/bb", None, Some(None)),
    ] {
        if let Some(now) = now {
            table.blocks.insert(path(name), vec![now]);
        }
        if let Some(before) = before {
            let before = before.map(|value| Before { value: vec![value] });
            table.revert.insert(path(name), before);
        }
    }
    let converted = run(&table, &ids, &Sources::default()).unwrap();
    assert_eq!(json::to_json(&converted.storage).unwrap(), plain);
    assert_eq!(
        left(&converted),
        [
            ("sealed_tx_commitment_aa", false, true),
            ("sealed_tx_commitment_bb", false, true),
            ("sorafs_repair_task_v1_aa", false, true),
            ("retail_day_identity_v1/aa", true, true),
            ("sealed_tx_commitment_aa", true, true),
        ]
    );
}

/// A pin that is still paid for at the cut. At its end the network takes it out of the counter
/// of its account, and a counter under the original digest would stop that block.
#[test]
fn the_counter_of_a_live_pin_is_where_the_new_account_looks_for_it() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, ids, _) = fixture();
    let pair = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let owner = AccountController::single(pair.public_key().clone());
    let place = |frame: &[u8]| {
        let digest = hex::encode(blake3_256(frame));
        path(&format!("sorafs_pin_accounting_v1/authority/{digest}"))
    };
    let (old, new) = (place(&frame(&owner)), place(&new_frame(&owner)));
    assert_ne!(old, new);
    let (one, two) = (vec![1, 0, 64], vec![2, 0, 128]);
    table.blocks.insert(old.clone(), two.clone());
    table.revert.insert(old.clone(), undo(&one));
    // Only the pin names the account.
    let pin = format!(
        r#"{{"submitted_by":"{}","status":{{"status":"approved","value":7}}}}"#,
        text(&owner).unwrap()
    );
    let pins = format!(r#"{{"revert":{{}},"blocks":{{"aa":{pin}}}}}"#);
    let world = BTreeMap::from([("pin_manifests", std::borrow::Cow::Borrowed(pins.as_str()))]);
    let sources = Sources::read(&world).unwrap();
    let converted = run(&table, &ids, &sources).unwrap();
    let rows = &converted.storage;
    assert_eq!(rows.blocks[&new], two);
    assert_eq!(rows.revert[&new].as_ref().unwrap().value, one);
    assert!(!rows.blocks.contains_key(&old) && !rows.revert.contains_key(&old));
    assert_eq!(converted.summary.sorafs, 2);
    // Without the pin nobody knows the account, and the State is refused with the path.
    let codes = [(old, 1621)].to_vec();
    assert_eq!(refused(&table, &ids), Failed::Rows(codes));
}

/// The account of a contract is no ordinary one. Its owner can still give it a UID, an
/// institution or the right to read a rule, in both images.
#[test]
fn the_account_of_a_contract_moves_in_the_rows_of_an_asset() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, mut ids, [user, ..]) = fixture();
    let network = NetworkId::from(HashOf::from_untyped_unchecked(Hash::new(b"genesis")));
    let address = ContractAddress::derive(
        &network,
        &user.account_id().unwrap(),
        1,
        DataSpaceId::new(0),
    )
    .unwrap();
    let pair = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let program = AccountController::single(pair.public_key().clone());
    let subject = address.subject_id();
    ids.insert(text(&program).unwrap(), subject.to_string());
    let def = digest(&asset().to_string());
    let (old, new) = (
        digest(&text(&program).unwrap()),
        digest(&subject.to_string()),
    );
    let uid = [10; 32];
    let rows = [
        (
            format!("{POLICY}/{def}/{}", hex::encode(uid)),
            norito::encode_canonical(&Policy {
                asset_definition_id: asset(),
                uid,
                revision: 1,
                accounts: BTreeSet::from([program.clone()]),
                holding_limit: None,
                daily_window: AssetUidDailyWindowV1::UtcDay,
                daily_spend_limit: None,
                daily_outgoing_limit: None,
            }),
        ),
        (
            format!("{BINDING}/{def}/{old}"),
            norito::encode_canonical(&Binding {
                asset_definition_id: asset(),
                account_id: program.clone(),
                uid,
            }),
        ),
        (
            format!("{READER}/{def}/{old}"),
            norito::encode_canonical(&AssetUidPolicyReaderV1 {
                asset_definition_id: asset(),
                controller: address,
                revision: 1,
                enabled: true,
            }),
        ),
    ];
    for (at, row) in rows {
        let row = row.unwrap();
        table.revert.insert(path(&at), undo(&row));
        table.blocks.insert(path(&at), row);
    }
    let converted = run(&table, &ids, &Sources::default()).unwrap();
    let rows = &converted.storage;
    let policy = path(&format!("{POLICY}/{def}/{}", hex::encode(uid)));
    let policy: AssetUidPolicyV1 = canonical(&rows.blocks[&policy], 0).unwrap();
    assert_eq!(policy.accounts, BTreeSet::from([subject.clone()]));
    let binding = path(&format!("{BINDING}/{def}/{new}"));
    let row: AssetUidBindingV1 = canonical(&rows.blocks[&binding], 0).unwrap();
    assert_eq!((row.account_id, row.uid), (subject, uid));
    let reader = path(&format!("{READER}/{def}/{new}"));
    for at in [&binding, &reader] {
        assert_eq!(rows.revert[at].as_ref().unwrap().value, rows.blocks[at]);
    }
    for kind in [BINDING, READER] {
        let at = path(&format!("{kind}/{def}/{old}"));
        assert!(!rows.blocks.contains_key(&at) && !rows.revert.contains_key(&at));
    }
}

/// The original release writes the approval of an owner beside the attestation. Its institution
/// must be there, or nobody could answer who gets the money.
#[test]
fn a_link_moves_in_both_images_and_needs_its_institution() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut table, ids, [user, bank, _]) = fixture();
    let def = digest(&asset().to_string());
    // The record of this release with the original controllers, member by member.
    let row = |revision: u64| links::tests::sample(&user, &bank, revision);
    let at = |id: &str| path(&format!("{LINK}/{def}/{}", digest(id)));
    let old = at(&text(&user).unwrap());
    let new = at(&user.account_id().unwrap().to_string());
    table.blocks.insert(old.clone(), row(2));
    table.revert.insert(old.clone(), undo(&row(1)));
    let converted = run(&table, &ids, &Sources::default()).unwrap();
    let rows = &converted.storage;
    let read = |raw: &[u8]| canonical::<AssetFiLinkV1>(raw, 0).unwrap();
    let now = read(&rows.blocks[&new]);
    assert_eq!(now.account_id, user.account_id().unwrap());
    assert_eq!(now.fi_account_id, bank.account_id().unwrap());
    assert_eq!(now.revision, 2);
    let before = read(&rows.revert[&new].as_ref().unwrap().value);
    assert_eq!(before.revision, 1);
    assert!(!rows.blocks.contains_key(&old) && !rows.revert.contains_key(&old));

    table.blocks.retain(|at, _| namespace(at) != FI);
    let Failed::Rows(rows) = refused(&table, &ids) else {
        panic!("a row stops this conversion")
    };
    let kinds: Vec<_> = rows
        .iter()
        .map(|(at, code)| (namespace(at), *code))
        .collect();
    assert_eq!(kinds, [(ATTESTATION, 1128), (LINK, 1128)]);
}

/// The owner of an asset chooses the UID of a rule, an institution the reference of a link, the
/// issuer of a retail limit the digest of an identity, and whoever pins the digest of his
/// manifest. Each can be the digest of an original account, also by accident.
#[test]
fn a_chosen_digest_of_an_account_stops_nothing_in_either_image() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (_, _, [user, ..]) = fixture();
    let forms = [
        frame(&user),
        norito::codec::Encode::encode(&user),
        predecessor_id_bytes(&user).unwrap(),
        text(&user).unwrap().into_bytes(),
    ];
    let digests = forms.iter().flat_map(|form| {
        [
            <[u8; 32]>::from(Hash::new(form)),
            sha256(form),
            blake3_256(form),
        ]
    });
    for chosen in digests {
        let (mut table, ids, [user, bank, _]) = under(chosen, chosen);
        let digits = hex::encode(chosen);
        let def = digest(&asset().to_string());
        let link = |id: &str| path(&format!("{LINK}/{def}/{}", digest(id)));
        let from = link(&text(&user).unwrap());
        let row = links::tests::referring(&user, &bank, 1, chosen);
        table.blocks.insert(from, row);
        for at in [
            format!("sorafs_pin_accounting_v1/status/retired/{digits}"),
            format!("sorafs_pin_accounting_v1/lineage/{digits}"),
            format!("retail_day_usage_v1/aa/7/{digits}/0"),
        ] {
            table.blocks.insert(path(&at), vec![1]);
        }
        for (at, row) in &table.blocks {
            if at.as_ref() != "multisig/proposal/example" {
                table.revert.insert(at.clone(), undo(row));
            }
        }
        let converted = run(&table, &ids, &Sources::default()).unwrap();
        assert!(converted.left.is_empty());
        let rows = &converted.storage;
        assert_eq!(rows.blocks.len(), table.blocks.len());
        let id = user.account_id().unwrap();
        let policy = path(&format!("{POLICY}/{def}/{digits}"));
        let policy: AssetUidPolicyV1 = canonical(&rows.blocks[&policy], 0).unwrap();
        assert_eq!(policy.uid, chosen);
        assert_eq!(policy.accounts, BTreeSet::from([id.clone()]));
        let link = &rows.revert[&link(&id.to_string())];
        let link: AssetFiLinkV1 = canonical(&link.as_ref().unwrap().value, 0).unwrap();
        assert_eq!((link.reference_digest, link.account_id), (chosen, id));
        // The path of an attestation ends with the reference.
        let ends = rows.blocks.keys().map(AsRef::<str>::as_ref);
        let attested: Vec<_> = ends.filter(|at| at.starts_with(ATTESTATION)).collect();
        assert!(matches!(attested[..], [at] if at.ends_with(&digits)));
    }
}

/// The rows of a captured State after the conversion. The variable `folder` names a folder with
/// one file for each member of the State, and the addresses come from the table that another
/// program derived.
///
/// Every row of the release itself is searched for each account in each form, also as a digest.
/// A hit is a mistake of a rule, or a place that a caller chooses and that `state_rows::chosen`
/// does not name yet.
fn captured(folder: &str) {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let folder = std::env::var(folder).expect("set the folder of the captured State");
    let ids = std::env::var("TAIRA_ADDRESS_TABLE").expect("set TAIRA_ADDRESS_TABLE");
    let ids: Addresses = std::fs::read_to_string(ids)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split('\t');
            let mut next = || fields.next().unwrap().to_owned();
            (next(), next())
        })
        .collect();
    let read = |name: &str| {
        let file = Path::new(&folder).join(format!("world.{name}.json"));
        std::fs::read_to_string(file).unwrap()
    };
    let pins = Parts::from([("pin_manifests", read("pin_manifests").into())]);
    let sources = Sources::read(&pins).unwrap();
    let raw = read("smart_contract_state");
    let converted = convert_rows(raw.trim_end(), &ids, &sources).unwrap();
    let rows = converted.storage.blocks.keys();
    assert!(rows.filter(|at| contract(at).is_none()).count() > 4_000);
    let found = mentioned(&converted.storage, &ids, &sources);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE and TAIRA_ADDRESS_TABLE"]
fn the_captured_rows_at_22508_name_no_original_account_any_more() {
    captured("TAIRA_REAL_STATE");
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE_22483 and TAIRA_ADDRESS_TABLE"]
fn the_captured_rows_at_22483_name_no_original_account_any_more() {
    captured("TAIRA_REAL_STATE_22483");
}

/// Every reciprocal check names the rows that do not fit.
#[test]
fn a_broken_pair_of_rows_is_named_from_both_sides() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (table, ids, _) = fixture();
    let without = |kind: &str| {
        let mut table = parse(&json::to_json(&table).unwrap()).unwrap();
        table.blocks.retain(|at, _| namespace(at) != kind);
        let Failed::Rows(rows) = refused(&table, &ids) else {
            panic!("a row stops this conversion")
        };
        let kinds = rows
            .iter()
            .map(|(at, code)| (namespace(at).to_owned(), *code));
        kinds.collect::<Vec<_>>()
    };
    assert_eq!(without(BINDING), [(POLICY.to_owned(), 1127)]);
    assert_eq!(
        without(POLICY),
        [(BINDING.to_owned(), 1127), (USAGE.to_owned(), 1127)]
    );
    assert_eq!(without(FI), [(ATTESTATION.to_owned(), 1128)]);
}

/// Two rows at one place name each other. Nothing decides which one wins.
#[test]
fn a_place_that_is_taken_refuses_both_rows() {
    let (mut rows, mut stop) = (Finished::new(), Refused::new());
    let place = path("sc/aa/x");
    let [one, two] = ["sc/aa/one", "sc/aa/two"].map(path);
    put(&mut rows, &mut stop, place.clone(), &one, Some(vec![1]));
    assert!(stop.is_empty());
    put(&mut rows, &mut stop, place.clone(), &two, Some(vec![2]));
    assert_eq!(stop, Refused::from([(one.clone(), 1129), (two, 1129)]));
    assert_eq!(rows, Finished::from([(place, (one, Some(vec![1])))]));
}

/// An undo row that only says "was absent" gives no path for these kinds, so it is left out.
#[test]
fn an_undo_row_without_a_path_is_left_out_and_a_path_without_an_account_stays() {
    let none = Addresses::new();
    let mut rekey = Rekey::new(&none, std::iter::empty()).unwrap();
    for kind in [BINDING, SYSTEM, READER, FI, ATTESTATION, LINK] {
        assert_eq!(absent(&path(&format!("{kind}/a/b")), &mut rekey), Ok(None));
    }
    let receipt = path(&format!("{RECEIPT}a/b/c/0"));
    assert_eq!(absent(&receipt, &mut rekey), Ok(None));
    for kind in [POLICY, USAGE, ENROLLMENT, "lc"] {
        let at = path(&format!("{kind}/a"));
        assert_eq!(absent(&at, &mut rekey), Ok(Some((at.clone(), None))));
    }
    assert_eq!(absent(&path("future/a"), &mut rekey), Err(1619));
}
